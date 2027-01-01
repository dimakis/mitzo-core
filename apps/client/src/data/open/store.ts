// Opening a chat (docs/app.md sections 4.5 and 4.9; slice 13). The sheet
// reads the kernel's admitted manifests and enrolled accounts and the
// gateway's configured repositories, and makes one `session.open` on this
// device: the gateway forwards it as made (rule 5).
//
// The gateway first gives the text the chat is told and its digest, and this
// device checks the one against the other (`instructions.ts`).
//
// For a chat on a repository the gateway then makes a working copy for it,
// a new clone the session will own, and this device names the copy's path in
// the open's `write_roots`. One open attempt has one request identifier for
// its copy and one command ID: after a lost answer the same ones are sent
// again, so a retry makes neither a second copy nor a second session.

import { create } from 'zustand';
import { callGateway, type KernelStatus, type Refusal, type Result } from '../gateway';
import type { EventSourceFactory } from '../events';
import { useSession } from '../store';
import { checkTold, readOpening, type Knowledge, type Told } from './instructions';
import type { AccountView, Capability, ManifestView } from './picker';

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
  /** Whether it starts with the owner's published knowledge. */
  knowledge: Knowledge;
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
  };
}

type Stage = 'instructions' | 'working_copy' | 'open';

/** One attempt to open a chat, and what became of it. */
export interface Attempt {
  choice: OpenChoice;
  /** The working-copy request's identifier: the same again gets the same copy. */
  request: string;
  /** What the chat is told, once the gateway gave it and this device checked it. */
  told?: Told;
  /** The working copy, once the gateway made it. */
  copy?: { repository: string; path: string };
  /** The command, once made: sent again unchanged after a lost answer. */
  envelope?: OpenEnvelope;
  state: 'sending' | 'refused' | 'uncertain' | 'opened';
  /** Which step did not succeed. */
  stage?: Stage;
  refusal?: Refusal;
  /** The new session, once opened. */
  session?: string;
}

export interface OpenState {
  manifests: Source<ManifestView[]>;
  accounts: Source<AccountView[]>;
  repositories: Source<string[]>;
  /** The revision of the owner's knowledge a chat opened now starts with, or why there is none. */
  knowledge: Source<string>;
  /** What an open chat was told, by session, once asked for; null if its opening does not say. */
  toldOf: Record<string, Source<Told | null>>;
  /**
   * The harness of each chat opened from this device, by `harnessKey`: the
   * kernel's owner and the session, since session numbers start again in a
   * new installation. A bounded cache.
   */
  harnessOf: Record<string, string>;
  attempt: Attempt | null;
  /** Reads the manifests, accounts, repositories and knowledge again. */
  load(): Promise<void>;
  /**
   * Reads what `session` was told. `digest` is its opening's, null if that
   * had none, and undefined if the opening has not been read here.
   */
  readTold(session: string, digest: string | null | undefined): Promise<void>;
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
  factory?: EventSourceFactory;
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

  async function knowledge(): Promise<Result<string>> {
    const r = await read('/api/knowledge');
    if (!r.ok) {
      console.warn('[mitzo] no knowledge for new chats', { stage: 'knowledge_read', ...r.refusal });
      return r;
    }
    const revision = isObject(r.value) ? r.value.revision : undefined;
    return typeof revision === 'string'
      ? { ok: true, value: revision }
      : { ok: false, refusal: unexpected };
  }

  /** The text for a chat as `choice` describes it, checked. */
  async function prepare(choice: OpenChoice): Promise<Result<Told>> {
    const r = await post('/api/instructions', {
      working_copy: choice.repository !== undefined,
      knowledge: choice.knowledge,
    });
    if (!r.ok) return r;
    const told = await checkTold(r.value);
    // With knowledge if the owner asked for it, and only then.
    if (told.ok && (told.value.revision !== undefined) !== (choice.knowledge === 'latest')) {
      return { ok: false, refusal: unexpected };
    }
    return told;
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

    function loginMayHaveEnded(refusal: Refusal) {
      if (refusal.source === 'gateway' && (refusal.code === 'not_signed_in' || refusal.code === 'login_expired')) {
        useSession.getState().loginEnded(refusal);
      }
    }

    function failed(stage: Stage, refusal: Refusal): null {
      const a = get().attempt;
      console.warn('[mitzo] chat not opened', {
        stage,
        source: refusal.source,
        code: refusal.code,
        commandId: a?.envelope?.id,
      });
      loginMayHaveEnded(refusal);
      // Asking for the text opens nothing, so a lost answer leaves no doubt.
      const lost = stage !== 'instructions' && uncertain(refusal);
      update({ state: lost ? 'uncertain' : 'refused', stage, refusal });
      return null;
    }

    function connectedKernel() {
      const kernel = useSession.getState().kernel;
      return kernel?.state === 'connected' ? kernel : null;
    }
    const noKernel: Refusal = { source: 'gateway', code: 'kernel_unreachable' };

    /** Runs the current attempt from where it stands. */
    async function proceed(): Promise<string | null> {
      const a = get().attempt;
      if (!a) return null;
      update({ state: 'sending', stage: undefined, refusal: undefined });
      if (!a.envelope && !connectedKernel()) return failed('open', noKernel);

      // First, so that a chat with nothing to be told leaves no working copy.
      let told = a.told;
      if (!told) {
        const r = await prepare(a.choice);
        // What New chat says of the knowledge follows what was just found.
        if (r.ok && r.value.revision !== undefined) {
          set({ knowledge: { state: 'loaded', value: r.value.revision } });
        } else if (!r.ok && r.refusal.source === 'gateway' && r.refusal.code === 'knowledge_unavailable') {
          set({ knowledge: { state: 'failed', refusal: r.refusal } });
        }
        if (!r.ok) return failed('instructions', r.refusal);
        told = r.value;
        update({ told });
      }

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
        const kernel = connectedKernel();
        if (!kernel) return failed('open', noKernel);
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
              instructions: told.digest,
              mode: c.mode,
              budget: c.budget,
              ...(copy ? { write_roots: [copy.path] } : {}),
            },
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
      knowledge: { state: 'idle' },
      toldOf: {},
      harnessOf: readHarnesses(storage),
      attempt: null,

      async load() {
        set({
          manifests: { state: 'loading' },
          accounts: { state: 'loading' },
          repositories: { state: 'loading' },
          knowledge: { state: 'loading' },
        });
        const [m, a, r, k] = await Promise.all([
          list<ManifestView>('/api/manifests', 'manifests'),
          list<AccountView>('/api/accounts', 'accounts'),
          repositories(),
          knowledge(),
        ]);
        set({
          manifests: source(m),
          accounts: source(a),
          repositories: source(r),
          knowledge: source(k),
        });
      },

      async readTold(session, digest) {
        // What a chat was told never changes, so one read is enough.
        const known = get().toldOf[session]?.state;
        if (known === 'loading' || known === 'loaded') return;
        const keep = (to: Source<Told | null>) =>
          set((s) => ({ toldOf: { ...s.toldOf, [session]: to } }));
        keep({ state: 'loading' });
        const named: Result<string | null> =
          digest === undefined
            ? await readOpening(session, (k) => useSession.getState().setKernel(k), deps.factory)
            : { ok: true, value: digest };
        let told: Result<Told | null>;
        if (!named.ok) told = named;
        else if (named.value === null) told = { ok: true, value: null };
        else {
          const r = await read(`/api/instructions/${encodeURIComponent(named.value)}`);
          told = r.ok ? await checkTold(r.value) : r;
          if (told.ok && told.value?.digest !== named.value) told = { ok: false, refusal: unexpected };
        }
        if (!told.ok) {
          console.warn('[mitzo] could not read what a chat was told', {
            stage: 'instructions_read',
            source: told.refusal.source,
            code: told.refusal.code,
            session,
          });
          loginMayHaveEnded(told.refusal);
        }
        keep(source(told));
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
