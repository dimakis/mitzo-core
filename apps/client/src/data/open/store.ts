// Opening a chat (docs/app.md sections 4.5 and 4.9; slice 13). The sheet
// reads the kernel's admitted manifests and enrolled accounts and the
// gateway's configured repositories, and makes one `session.open` on this
// device: the gateway forwards it as made (rule 5).
//
// For a chat on a repository the gateway first makes a working copy for it,
// a new clone the session will own, and this device names the copy's path in
// the open's `write_roots`. One open attempt has one request identifier for
// its copy and one command ID: after a lost answer the same ones are sent
// again, so a retry makes neither a second copy nor a second session.
//
// The open also lets the services process deliver into the chat, if the
// gateway has one (kernel note, section 3.5): only the owner can grant that,
// and without it nothing from the session inbox ever reaches the chat.

import { create } from 'zustand';
import { callGateway, createGateway, type KernelStatus, type Refusal, type Result } from '../gateway';
import { useSession } from '../store';
import type { AccountView, Capability, ManifestView } from './picker';

/**
 * The digest of empty session instructions. Knowledge (section 3.7, slice
 * 17) is not attached yet, so a chat without a working copy opens without
 * instructions.
 */
export const NO_INSTRUCTIONS =
  'sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855';

/**
 * What a chat with a working copy is told: one fixed line, so that it
 * follows its repository's instructions (docs/mvp.md line 3.3c). The open
 * carries the digest only. The daemon has the text
 * (crates/kerneld/src/working-copy-instructions.txt) and gives it to the
 * harness; a test compares the two, and the digest with the text.
 */
export const WORKING_COPY_INSTRUCTIONS = {
  text:
    'Before anything else, read AGENTS.md at the root of your working copy, the directory you ' +
    'start in, and CLAUDE.md beside it if there is one, and follow what they say about working ' +
    'in this repository.',
  digest: 'sha256:df0f9bc4dfe9d1f9868e61e9ad1adc63a9a6633586a3bc5e497ada1fa50ba057',
} as const;

/** The digest of the instructions a chat opens with, with or without a working copy. */
export function instructionsDigest(workingCopy: boolean): string {
  return workingCopy ? WORKING_COPY_INSTRUCTIONS.digest : NO_INSTRUCTIONS;
}

/** The budget a new chat is offered, in requests. The owner changes it on the sheet. */
export const DEFAULT_BUDGET = 1000;

export type Mode = 'ask' | 'agent' | 'auto';

/** What the owner chose on the sheet. */
export interface OpenChoice {
  harness: string;
  account: string;
  model: string;
  mode: Mode;
  budget: number;
  /** A configured repository's name, for a chat with a working copy. */
  repository?: string;
}

/** One source the sheet reads (rule 3: one that fails says so, by name). */
export type Source<T> =
  | { state: 'idle' }
  | { state: 'loading' }
  | { state: 'loaded'; value: T }
  | { state: 'failed'; refusal: Refusal };

export interface OpenEnvelope {
  id: string;
  owner: string;
  generation: number;
  command: {
    method: 'session.open';
    config: {
      harness: string;
      account: string;
      model: string;
      instructions: string;
      mode: Mode;
      budget: number;
      write_roots?: string[];
    };
    /** The owner's grants to named services in the new session. */
    serves?: { name: string; deliver: boolean; restart: boolean }[];
  };
}

/** One attempt to open a chat, and what became of it. */
export interface Attempt {
  choice: OpenChoice;
  /** The working-copy request's identifier: the same again gets the same copy. */
  request: string;
  /** The working copy, once the gateway made it. */
  copy?: { repository: string; path: string };
  /** The command, once made: sent again unchanged after a lost answer. */
  envelope?: OpenEnvelope;
  state: 'sending' | 'refused' | 'uncertain' | 'opened';
  /** Which step did not succeed. */
  stage?: 'working_copy' | 'open';
  refusal?: Refusal;
  /** The new session, once opened. */
  session?: string;
}

export interface OpenState {
  manifests: Source<ManifestView[]>;
  accounts: Source<AccountView[]>;
  repositories: Source<string[]>;
  /**
   * The harness of each chat opened from this device, by `harnessKey`: the
   * kernel's owner and the session, since session numbers start again in a
   * new installation. A bounded cache.
   */
  harnessOf: Record<string, string>;
  attempt: Attempt | null;
  /** Reads the manifests, accounts and repositories again. */
  load(): Promise<void>;
  /** Opens a chat. The new session's ID once the kernel admitted it, otherwise null. */
  open(choice: OpenChoice): Promise<string | null>;
  /** Sends an uncertain attempt again, with the same copy request and command. */
  retry(): Promise<string | null>;
  /** Forgets the last attempt, whatever became of it. */
  dismiss(): void;
  /**
   * A fresh sheet: forgets an attempt that opened or was refused. An
   * uncertain one is kept, so that it is settled and not replaced.
   */
  fresh(): void;
}

export interface OpenDeps {
  fetchImpl?: typeof fetch;
  newId?: () => string;
  storage?: Pick<Storage, 'getItem' | 'setItem'> | null;
}

const HARNESS_KEY = 'mitzo.harnessOf';
/** The most chats whose harness this device keeps; the oldest go first. */
export const HARNESS_CACHE_MAX = 500;

/** A chat's key in the harness cache: its kernel's owner and its session. */
export function harnessKey(owner: string, session: string): string {
  return `${owner}/${session}`;
}

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

/** The gateway's answers that mean the request may have happened. */
function uncertain(r: Refusal): boolean {
  return (
    (r.source === 'gateway' && r.code === 'outcome_unknown') ||
    (r.source === 'network' && (r.code === 'unreachable' || r.code === 'unexpected_answer'))
  );
}

const unexpected: Refusal = { source: 'network', code: 'unexpected_answer' };

function defaultStorage(): Pick<Storage, 'getItem' | 'setItem'> | null {
  try {
    return typeof localStorage === 'undefined' ? null : localStorage;
  } catch {
    return null;
  }
}

function readHarnesses(storage: OpenDeps['storage']): Record<string, string> {
  if (!storage) return {};
  try {
    const v: unknown = JSON.parse(storage.getItem(HARNESS_KEY) ?? '{}');
    if (!isObject(v)) return {};
    return Object.fromEntries(
      Object.entries(v).filter((e): e is [string, string] => typeof e[1] === 'string'),
    );
  } catch (e) {
    console.warn('[mitzo] could not read the harness cache', {
      stage: 'open',
      code: 'cache_unreadable',
      error: String(e),
    });
    return {};
  }
}

export function createOpenStore(deps: OpenDeps = {}) {
  const fetchImpl = deps.fetchImpl;
  const newId = deps.newId ?? (() => crypto.randomUUID());
  const storage = deps.storage === undefined ? defaultStorage() : deps.storage;

  const gateway = createGateway(fetchImpl);
  const read = (path: string) =>
    callGateway(path, { method: 'GET' }, { fetchImpl, read: true });
  const post = (path: string, body: unknown) =>
    callGateway(
      path,
      {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(body),
      },
      { fetchImpl },
    );

  /** A current-state read's list member, or the refusal. */
  async function list<T>(path: string, member: string): Promise<Result<T[]>> {
    const r = await read(path);
    if (!r.ok) return r;
    const result = isObject(r.value) ? r.value.result : undefined;
    const items = isObject(result) ? result[member] : undefined;
    return Array.isArray(items) ? { ok: true, value: items as T[] } : { ok: false, refusal: unexpected };
  }

  async function repositories(): Promise<Result<string[]>> {
    const r = await read('/api/repositories');
    if (!r.ok) return r;
    const items = isObject(r.value) ? r.value.repositories : undefined;
    if (!Array.isArray(items)) return { ok: false, refusal: unexpected };
    const names = items.map((i) => (isObject(i) ? i.name : undefined));
    return names.every((n): n is string => typeof n === 'string')
      ? { ok: true, value: names }
      : { ok: false, refusal: unexpected };
  }

  return create<OpenState>()((set, get) => {
    const source = <T>(r: Result<T>): Source<T> =>
      r.ok ? { state: 'loaded', value: r.value } : { state: 'failed', refusal: r.refusal };

    const update = (a: Partial<Attempt>) =>
      set((s) => (s.attempt ? { attempt: { ...s.attempt, ...a } } : {}));

    function remember(owner: string, session: string, harness: string) {
      const key = harnessKey(owner, session);
      const kept = Object.entries(get().harnessOf).filter(([k]) => k !== key);
      const harnessOf = Object.fromEntries([
        ...kept.slice(Math.max(0, kept.length - (HARNESS_CACHE_MAX - 1))),
        [key, harness],
      ]);
      set({ harnessOf });
      try {
        storage?.setItem(HARNESS_KEY, JSON.stringify(harnessOf));
      } catch (e) {
        console.warn('[mitzo] could not keep the harness cache', {
          stage: 'open',
          code: 'cache_unwritable',
          session,
          error: String(e),
        });
      }
    }

    function failed(stage: 'working_copy' | 'open', refusal: Refusal): null {
      const a = get().attempt;
      console.warn('[mitzo] chat not opened', {
        stage,
        source: refusal.source,
        code: refusal.code,
        commandId: a?.envelope?.id,
      });
      if (refusal.source === 'gateway' && (refusal.code === 'not_signed_in' || refusal.code === 'login_expired')) {
        useSession.getState().loginEnded(refusal);
      }
      // Before there is a command, nothing can have opened.
      const lost = uncertain(refusal) && (stage === 'working_copy' || a?.envelope !== undefined);
      update({ state: lost ? 'uncertain' : 'refused', stage, refusal });
      return null;
    }

    /** Runs the current attempt from where it stands. */
    async function proceed(): Promise<string | null> {
      const a = get().attempt;
      if (!a) return null;
      update({ state: 'sending', stage: undefined, refusal: undefined });

      let copy = a.copy;
      if (a.choice.repository && !copy) {
        const r = await post('/api/working-copies', {
          repository: a.choice.repository,
          request: a.request,
        });
        if (!r.ok) return failed('working_copy', r.refusal);
        const v = r.value;
        if (!isObject(v) || typeof v.path !== 'string' || typeof v.repository !== 'string') {
          return failed('working_copy', unexpected);
        }
        copy = { repository: v.repository, path: v.path };
        update({ copy });
      }

      let envelope = a.envelope;
      if (!envelope) {
        const kernel = useSession.getState().kernel;
        if (kernel?.state !== 'connected') {
          return failed('open', { source: 'gateway', code: 'kernel_unreachable' });
        }
        // Asked for now, not remembered: the services may have been set up
        // since this device last asked, and a chat opened without the grant
        // stays without it. So a failure to ask opens nothing.
        const me = await gateway.me();
        if (!me.ok) return failed('open', me.refusal);
        const service = me.value.services;
        const c = a.choice;
        envelope = {
          // A bare UUID, as every command of this client has: the gateway
          // tells the chats opened here by it (`opened_in_app` in
          // apps/gateway/src/chats.rs), and never lists them as runs.
          id: newId(),
          owner: kernel.owner,
          generation: kernel.generation,
          command: {
            method: 'session.open',
            config: {
              harness: c.harness,
              account: c.account,
              model: c.model,
              instructions: instructionsDigest(copy !== undefined),
              mode: c.mode,
              budget: c.budget,
              ...(copy ? { write_roots: [copy.path] } : {}),
            },
            ...(service === undefined
              ? {}
              : { serves: [{ name: service, deliver: true, restart: false }] }),
          },
        };
        update({ envelope });
      }

      const r = await post('/api/command', envelope);
      if (!r.ok) return failed('open', r.refusal);
      const result = isObject(r.value) ? r.value.result : undefined;
      const answer = isObject(result) ? result.answer : undefined;
      const receipt = isObject(result) ? result.receipt : undefined;
      const admitted = isObject(receipt) ? receipt.admitted : undefined;
      const session = isObject(admitted) ? admitted.session : undefined;
      if ((answer === 'admitted' || answer === 'duplicate') && typeof session === 'string') {
        remember(envelope.owner, session, a.choice.harness);
        update({ state: 'opened', session });
        return session;
      }
      return failed('open', unexpected);
    }

    return {
      manifests: { state: 'idle' },
      accounts: { state: 'idle' },
      repositories: { state: 'idle' },
      harnessOf: readHarnesses(storage),
      attempt: null,

      async load() {
        set({
          manifests: { state: 'loading' },
          accounts: { state: 'loading' },
          repositories: { state: 'loading' },
        });
        const [m, a, r] = await Promise.all([
          list<ManifestView>('/api/manifests', 'manifests'),
          list<AccountView>('/api/accounts', 'accounts'),
          repositories(),
        ]);
        set({ manifests: source(m), accounts: source(a), repositories: source(r) });
      },

      async open(choice) {
        const prior = get().attempt;
        // An attempt in flight, or one whose answer was lost, is not
        // replaced: the lost one may have opened a chat, and only sending it
        // again (`retry`) settles that without opening a second.
        if (prior?.state === 'sending' || prior?.state === 'uncertain') return null;
        // A working copy made for an attempt the kernel refused is used again
        // by the next attempt on the same repository: nothing else has it.
        const reuse =
          prior?.state === 'refused' &&
          prior.copy !== undefined &&
          prior.choice.repository === choice.repository;
        set({
          attempt: {
            choice,
            request: reuse ? prior.request : newId(),
            ...(reuse ? { copy: prior.copy } : {}),
            state: 'sending',
          },
        });
        return proceed();
      },

      async retry() {
        if (get().attempt?.state !== 'uncertain') return null;
        return proceed();
      },

      dismiss() {
        set({ attempt: null });
      },

      fresh() {
        const state = get().attempt?.state;
        if (state === 'opened' || state === 'refused') set({ attempt: null });
      },
    };
  });
}

/** The app's open controller. */
export const useOpen = createOpenStore();

/**
 * The capabilities of `session`'s harness, as its manifest states them, or
 * undefined when this device cannot tell which harness it runs: the kernel's
 * events name the manifest by digest only, so a chat not opened here is
 * known only when exactly one manifest is admitted.
 */
export function capabilitiesOf(
  s: Pick<OpenState, 'manifests' | 'harnessOf'>,
  owner: string | undefined,
  session: string,
): ManifestView['capabilities'] | undefined {
  if (s.manifests.state !== 'loaded') return undefined;
  const manifests = s.manifests.value;
  const cached = owner === undefined ? undefined : s.harnessOf[harnessKey(owner, session)];
  const harness = cached ?? (manifests.length === 1 ? manifests[0].harness : undefined);
  return manifests.find((m) => m.harness === harness)?.capabilities;
}

/** Whether `session`'s harness lacks `capability`. Unknown is not lacking: the kernel decides. */
export function lacks(
  s: Pick<OpenState, 'manifests' | 'harnessOf'>,
  owner: string | undefined,
  session: string,
  capability: Capability,
): boolean {
  return capabilitiesOf(s, owner, session)?.[capability] === false;
}

/** The connected kernel's owner, which scopes the harness cache. */
export function ownerOf(kernel: KernelStatus | null): string | undefined {
  return kernel?.state === 'connected' ? kernel.owner : undefined;
}
