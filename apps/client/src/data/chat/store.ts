// The chat controller: one store for every chat screen and shell (FE-01,
// FE-20). It follows the kernel's events from a cursor, folds them into the
// chats (`model.ts`), and sends the owner's commands. Screens select from it
// and call its actions; they never call the gateway or open a stream.
//
// No polling (FE-12): state comes only from the event stream and from command
// answers. Events that arrive together are folded in one update, so a burst
// of catch-up events renders once (FE-03).

import { create } from 'zustand';
import { openEventStream, type EventSourceFactory, type KernelEvent } from '../events';
import { createGateway, type Gateway, type Refusal } from '../gateway';
import { useSession } from '../store';
import { applyEvents, EMPTY_CHATS, wouldSteer, type ChatSession, type Chats } from './model';

/** The stream as the screens show it. */
export type StreamState =
  /** Not opened yet. */
  | { state: 'idle' }
  /** Open, or reconnecting by itself (EventSource resumes from its cursor). */
  | { state: 'live' }
  /** Closed by the gateway; opening again from the last cursor after `inMs`. */
  | { state: 'reopening'; inMs: number }
  /** The kernel refused the read; it is not retried. */
  | { state: 'refused'; refusal: Refusal };

/** The longest wait before reopening a closed stream. */
export const MAX_REOPEN_MS = 30_000;
const FIRST_REOPEN_MS = 1_000;

/** One command as sent: kept so that an uncertain one is sent again unchanged. */
export interface CommandEnvelope {
  id: string;
  owner: string;
  generation: number;
  /** The command's body. `session` is absent only for installation commands (`budget.set_cap`). */
  command: { method: string; session?: string } & Record<string, unknown>;
}

/** What became of the owner's last action of one kind, until the next. */
export type Action =
  | { state: 'sending'; envelope?: CommandEnvelope }
  /** Refused: nothing was written. */
  | { state: 'refused'; refusal: Refusal }
  /** The answer was lost: it may have happened. Sending the same envelope again is safe. */
  | { state: 'uncertain'; refusal: Refusal; envelope: CommandEnvelope }
  /** The kernel had nothing to change. */
  | { state: 'no_effect' };

/** Keys of the actions a screen shows. */
export const actionKey = {
  compose: (session: string) => `compose:${session}`,
  cancel: (session: string) => `cancel:${session}`,
  op: (session: string, op: string) => `op:${session}:${op}`,
  /** A mode change from an approval card. */
  mode: (session: string) => `mode:${session}`,
  /** "Ask again" for an approval that expired. */
  ask: (session: string, op: string) => `ask:${session}:${op}`,
  steer: (session: string, steer: string) => `steer:${session}:${steer}`,
  /** A Needs-you item's action, one key per item (an approval uses `op` instead). */
  needs: (item: string) => `needs:${item}`,
};

export interface ChatState extends Chats {
  stream: StreamState;
  actions: Record<string, Action>;
  /** The steers (by `actionKey.steer`) the owner has sent again, which offer it no more. */
  resentSteers: Record<string, true>;
  /** The expired approvals (by `actionKey.ask`) the owner has asked again about. */
  askedAgain: Record<string, true>;
  /** Follows the kernel's events from the current cursor. Returns a function that stops. */
  follow(): () => void;
  /**
   * Sends the owner's message: a steer when a turn is running and no steer of
   * it is pending, otherwise a new turn. `true` once the kernel admitted it.
   */
  send(session: string, text: string): Promise<boolean>;
  /**
   * Sends the text of a steer the kernel did not deliver again, as a new
   * message, once: the owner decides (docs/app.md section 4.5).
   */
  resendSteer(session: string, steer: string): Promise<boolean>;
  /** Sends an uncertain action's envelope again, with the same command ID. */
  retry(key: string): Promise<boolean>;
  /** Cancels the session's current turn. */
  cancel(session: string): Promise<boolean>;
  approve(session: string, op: string): Promise<boolean>;
  reject(session: string, op: string): Promise<boolean>;
  /**
   * Sends a command body as a Needs-you item gives it, under `key`, with a
   * new envelope; the same outcome, refusal and retry rules as every action.
   */
  command(key: string, command: CommandEnvelope['command']): Promise<boolean>;
  /**
   * Changes the chat's mode (docs/app.md section 4.3, "Switch this chat to
   * Auto"). The kernel then revalidates any waiting approval under it.
   */
  setMode(session: string, mode: 'ask' | 'agent' | 'auto'): Promise<boolean>;
  /**
   * Submits one standard turn asking the agent to repeat a request whose
   * approval expired (section 4.3). Offered once for each operation.
   */
  askAgain(session: string, op: string, tool: string): Promise<boolean>;
  /** Forgets an action's outcome once it has been seen. */
  dismiss(key: string): void;
}

export interface ChatDeps {
  gateway?: Gateway;
  factory?: EventSourceFactory;
  /** Runs a flush of queued events; a frame later by default. */
  schedule?: (flush: () => void) => void;
  newId?: () => string;
}

/** The gateway's answers that mean the command may have happened. */
function uncertain(r: Refusal): boolean {
  return (
    (r.source === 'gateway' && r.code === 'outcome_unknown') ||
    (r.source === 'network' && (r.code === 'unreachable' || r.code === 'unexpected_answer'))
  );
}

/** A cursor's position, `c1.<seq>.<index>`, or null for one this client cannot read. */
function position(c: string): [bigint, bigint] | null {
  const m = /^c1\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/.exec(c);
  return m ? [BigInt(m[1]), BigInt(m[2])] : null;
}

/** Whether `cursor` is after `after`. A cursor this client cannot read is taken as after. */
export function isAfter(cursor: string, after: string): boolean {
  if (after === 'start') return true;
  const a = position(cursor);
  const b = position(after);
  if (!a || !b) return true;
  return a[0] > b[0] || (a[0] === b[0] && a[1] > b[1]);
}

function answerOf(v: unknown): string | undefined {
  return typeof v === 'object' && v !== null && typeof (v as { answer?: unknown }).answer === 'string'
    ? (v as { answer: string }).answer
    : undefined;
}

/** The standard turn "Ask again" submits (docs/app.md section 4.3). */
export function askAgainPrompt(tool: string, op: string): string {
  return (
    `Your request to use ${tool} (operation ${op}) was denied because its approval expired ` +
    'before I answered. If it is still needed, ask for it again.'
  );
}

/** Each transcript's owner inputs, read once per transcript (items change by identity). */
const ownerInputs = new WeakMap<ChatSession['items'], Set<string>>();

/**
 * Whether the log already holds this device's or another's "Ask again" for an
 * expired operation: an owner's input with its standard prompt, which names
 * the operation, so two expired calls of one tool are told apart. So the offer
 * is once per operation across reloads and devices, not only in this page's
 * memory.
 */
export function wasAskedAgain(chat: ChatSession, op: string, tool: string): boolean {
  let inputs = ownerInputs.get(chat.items);
  if (!inputs) {
    inputs = new Set(
      chat.items.flatMap((i) =>
        i.kind === 'input' && i.origin === 'owner' && i.text !== undefined ? [i.text] : [],
      ),
    );
    ownerInputs.set(chat.items, inputs);
  }
  return inputs.has(askAgainPrompt(tool, op));
}

export function createChatStore(deps: ChatDeps = {}) {
  const gateway = deps.gateway ?? createGateway();
  const schedule = deps.schedule ?? ((f) => setTimeout(f, 16));
  const newId = deps.newId ?? (() => crypto.randomUUID());

  return create<ChatState>()((set, get) => {
    let queue: KernelEvent[] = [];
    let flushScheduled = false;
    const flush = () => {
      flushScheduled = false;
      if (queue.length === 0) return;
      const events = queue;
      queue = [];
      // The gateway sends only events after the cursor; one that is not is a
      // duplicate, and folding it twice would show it twice.
      let last = get().cursor;
      const fresh = events.filter((e) => {
        if (isAfter(e.cursor, last)) {
          last = e.cursor;
          return true;
        }
        console.warn('[mitzo] event not after the cursor', {
          stage: 'event_stream',
          code: 'duplicate_event',
          cursor: e.cursor,
          after: last,
        });
        return false;
      });
      if (fresh.length === 0) return;
      const chats: Chats = { sessions: get().sessions, cursor: get().cursor };
      set(applyEvents(chats, fresh));
    };
    const enqueue = (e: KernelEvent) => {
      queue.push(e);
      if (!flushScheduled) {
        flushScheduled = true;
        schedule(flush);
      }
    };

    const setAction = (key: string, a: Action | null) =>
      set((s) => {
        const actions = { ...s.actions };
        if (a) actions[key] = a;
        else delete actions[key];
        return { actions };
      });

    /** Sends one envelope and records its outcome under `key`. */
    async function dispatch(key: string, envelope: CommandEnvelope): Promise<boolean> {
      // One command at a time per action: a second tap while the first is
      // out sends nothing.
      if (get().actions[key]?.state === 'sending') return false;
      setAction(key, { state: 'sending', envelope });
      const r = await gateway.command(envelope);
      if (r.ok) {
        const answer = answerOf(r.value);
        if (answer === 'admitted' || answer === 'duplicate') {
          setAction(key, null);
          return true;
        }
        if (answer === 'no_effect') {
          setAction(key, { state: 'no_effect' });
          return false;
        }
        console.warn('[mitzo] unreadable command answer', {
          stage: 'command',
          code: 'unexpected_answer',
          method: envelope.command.method,
          session: envelope.command.session,
          commandId: envelope.id,
        });
        setAction(key, {
          state: 'uncertain',
          refusal: { source: 'network', code: 'unexpected_answer' },
          envelope,
        });
        return false;
      }
      const refusal = r.refusal;
      if (refusal.source === 'gateway' && (refusal.code === 'not_signed_in' || refusal.code === 'login_expired')) {
        useSession.getState().loginEnded(refusal);
      }
      console.warn('[mitzo] command not admitted', {
        stage: 'command',
        source: refusal.source,
        code: refusal.code,
        method: envelope.command.method,
        session: envelope.command.session,
        commandId: envelope.id,
      });
      setAction(
        key,
        uncertain(refusal) ? { state: 'uncertain', refusal, envelope } : { state: 'refused', refusal },
      );
      return false;
    }

    /** A new envelope for `command`, or the refusal that stops it being sent. */
    function envelopeFor(
      command: CommandEnvelope['command'],
    ): { envelope: CommandEnvelope } | { refusal: Refusal } {
      const kernel = useSession.getState().kernel;
      if (kernel?.state !== 'connected') {
        return { refusal: { source: 'gateway', code: 'kernel_unreachable' } };
      }
      return {
        envelope: { id: newId(), owner: kernel.owner, generation: kernel.generation, command },
      };
    }

    async function run(key: string, command: CommandEnvelope['command']): Promise<boolean> {
      const made = envelopeFor(command);
      if ('refusal' in made) {
        setAction(key, { state: 'refused', refusal: made.refusal });
        return false;
      }
      return dispatch(key, made.envelope);
    }

    /**
     * Sends the owner's message under `key`: a steer when a turn is running
     * and no steer of it is pending, otherwise a new turn.
     */
    async function sendMessage(key: string, session: string, text: string): Promise<boolean> {
      const prior = get().actions[key];
      // The same text again after a lost answer goes with the same ID.
      if (prior?.state === 'uncertain') {
        const c = prior.envelope.command;
        if ((c.method === 'turn.steer' ? c.text : c.prompt) === text) {
          return dispatch(key, prior.envelope);
        }
      }
      const s = get().sessions[session];
      if (!s) {
        setAction(key, { state: 'refused', refusal: { source: 'read', code: 'unknown_session' } });
        return false;
      }
      const v = s.view;
      if (wouldSteer(v) && v.turn) {
        return run(key, {
          method: 'turn.steer',
          session,
          turn: v.turn.turn,
          instance: v.instance,
          text,
        });
      }
      return run(key, { method: 'turn.submit', session, expect: v.session_revision, prompt: text });
    }

    let stopFollowing: (() => void) | null = null;

    return {
      ...EMPTY_CHATS,
      stream: { state: 'idle' },
      actions: {},
      resentSteers: {},
      askedAgain: {},

      follow() {
        stopFollowing?.();
        let stopped = false;
        let timer: ReturnType<typeof setTimeout> | undefined;
        let close: () => void = () => {};
        let backoff = FIRST_REOPEN_MS;

        const open = () => {
          set({ stream: { state: 'live' } });
          close = openEventStream(
            get().cursor,
            {
              onEvent(e) {
                backoff = FIRST_REOPEN_MS;
                enqueue(e);
              },
              onStatus: (s) => useSession.getState().setKernel(s),
              onEnd(end) {
                flush();
                if (end.kind === 'login') {
                  useSession.getState().loginEnded({ source: 'gateway', code: end.code });
                  return;
                }
                if (end.kind === 'refused') {
                  console.warn('[mitzo] event read refused', {
                    stage: 'event_stream',
                    code: end.refusal.code,
                    cursor: get().cursor,
                  });
                  set({ stream: { state: 'refused', refusal: end.refusal } });
                  return;
                }
                // Closed by the gateway (for example, it restarted). If the
                // device is still signed in, open again from the last cursor.
                void useSession
                  .getState()
                  .check()
                  .then(() => {
                    if (stopped || useSession.getState().auth.state !== 'signed_in') return;
                    const wait = backoff;
                    backoff = Math.min(wait * 2, MAX_REOPEN_MS);
                    set({ stream: { state: 'reopening', inMs: wait } });
                    timer = setTimeout(open, wait);
                  });
              },
            },
            deps.factory,
          );
        };
        open();

        const stop = () => {
          stopped = true;
          if (timer !== undefined) clearTimeout(timer);
          close();
          flush();
          if (stopFollowing === stop) stopFollowing = null;
        };
        stopFollowing = stop;
        return stop;
      },

      async send(session, text) {
        return sendMessage(actionKey.compose(session), session, text);
      },

      async resendSteer(session, steer) {
        const key = actionKey.steer(session, steer);
        if (get().resentSteers[key]) return false;
        const s = get().sessions[session];
        const i = s?.steerRows[steer];
        const row = i === undefined ? undefined : s?.items[i];
        if (row?.kind !== 'steer' || row.text === undefined) return false;
        const ok = await sendMessage(key, session, row.text);
        if (ok) set((st) => ({ resentSteers: { ...st.resentSteers, [key]: true } }));
        return ok;
      },

      async retry(key) {
        const a = get().actions[key];
        if (a?.state !== 'uncertain') return false;
        const ok = await dispatch(key, a.envelope);
        // A once-only action admitted on its retry is done, as if admitted
        // the first time: it is offered no more.
        if (ok && key.startsWith('ask:')) {
          set((st) => ({ askedAgain: { ...st.askedAgain, [key]: true } }));
        }
        if (ok && key.startsWith('steer:')) {
          set((st) => ({ resentSteers: { ...st.resentSteers, [key]: true } }));
        }
        return ok;
      },

      async cancel(session) {
        const key = actionKey.cancel(session);
        const turn = get().sessions[session]?.view.turn;
        if (!turn || turn.state === 'ended') {
          setAction(key, { state: 'refused', refusal: { source: 'command', code: 'no_running_turn' } });
          return false;
        }
        return run(key, { method: 'turn.cancel', session, turn: turn.turn });
      },

      async approve(session, op) {
        return answer(session, op, 'op.approve');
      },

      async reject(session, op) {
        return answer(session, op, 'op.reject');
      },

      async command(key, command) {
        return run(key, command);
      },

      async setMode(session, mode) {
        const key = actionKey.mode(session);
        const v = get().sessions[session]?.view;
        if (!v) {
          setAction(key, { state: 'refused', refusal: { source: 'read', code: 'unknown_session' } });
          return false;
        }
        return run(key, { method: 'session.set_mode', session, expect: v.session_revision, mode });
      },

      async askAgain(session, op, tool) {
        const key = actionKey.ask(session, op);
        const chat = get().sessions[session];
        if (get().askedAgain[key] || (chat && wasAskedAgain(chat, op, tool))) return false;
        // After a lost answer the same command goes again, with the same ID,
        // so it cannot submit two turns.
        const prior = get().actions[key];
        if (prior?.state === 'sending') return false;
        if (prior?.state === 'uncertain') return get().retry(key);
        const v = chat?.view;
        if (!v) {
          setAction(key, { state: 'refused', refusal: { source: 'read', code: 'unknown_session' } });
          return false;
        }
        const ok = await run(key, {
          method: 'turn.submit',
          session,
          expect: v.session_revision,
          prompt: askAgainPrompt(tool, op),
        });
        if (ok) set((st) => ({ askedAgain: { ...st.askedAgain, [key]: true } }));
        return ok;
      },

      dismiss(key) {
        setAction(key, null);
      },
    };

    async function answer(session: string, op: string, method: 'op.approve' | 'op.reject') {
      const key = actionKey.op(session, op);
      const s = get().sessions[session];
      const i = s?.opRows[op];
      const row = i === undefined ? undefined : s?.items[i];
      if (row?.kind !== 'op' || !row.approval) {
        setAction(key, { state: 'refused', refusal: { source: 'command', code: 'stale' } });
        return false;
      }
      return run(key, { method, session, op, approval: row.approval.id });
    }
  });
}

/** The app's chat controller. */
export const useChat = createChatStore();
