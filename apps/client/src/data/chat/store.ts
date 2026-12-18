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
import { lacks, ownerOf, useOpen } from '../open/store';
import { useSession } from '../store';
import {
  applyEvents,
  applyRead,
  chatsFromList,
  EMPTY_CHATS,
  isAfter,
  parseSessionRead,
  wouldSteer,
  type ChatSession,
  type Chats,
  type SessionRead,
} from './model';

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
/** How often, and after how long, a failed one-session read is tried again. */
const SESSION_READ_ATTEMPTS = 3;
const SESSION_READ_RETRY_MS = 1_000;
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

/** A chat's transcript: its own session's events, read from the start of the log. */
export interface Transcript {
  chats: Chats;
  stream: StreamState;
}

export interface ChatState extends Chats {
  /**
   * Whether `sessions` has been read from the gateway's `sessions.list`. The
   * list's sessions come from that read and the events after its cursor; no
   * session is folded from the start of the log for the list.
   */
  listed: boolean;
  stream: StreamState;
  /** The transcripts of the chats opened on this device, by session. */
  transcripts: Record<string, Transcript>;
  actions: Record<string, Action>;
  /** The steers (by `actionKey.steer`) the owner has sent again, which offer it no more. */
  resentSteers: Record<string, true>;
  /** The expired approvals (by `actionKey.ask`) the owner has asked again about. */
  askedAgain: Record<string, true>;
  /**
   * Reads the sessions (once), then follows the kernel's events after the
   * read's cursor. Returns a function that stops.
   */
  follow(): () => void;
  /** Follows one chat's own events, from the start of the log or where it stopped. */
  openChat(session: string): () => void;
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

/** The gateway codes that pass by themselves: the kernel unreachable, or the gateway's index behind. */
const TRANSIENT_GATEWAY = new Set(['kernel_unreachable', 'index_behind']);

/**
 * A read that failed for a reason that passes (the gateway or the kernel was
 * unreachable, or the gateway's index had not caught up): tried again after a
 * wait. Anything else (a kernel read refusal, a gateway fault that will not
 * clear by itself, an answer this client cannot read) is shown as it is.
 */
function transient(r: Refusal): boolean {
  if (r.source === 'network') return r.code === 'unreachable';
  return r.source === 'gateway' && TRANSIENT_GATEWAY.has(r.code);
}

/** The gateway's answers that mean this device has no live login. */
function loginGone(r: Refusal): boolean {
  return r.source === 'gateway' && (r.code === 'not_signed_in' || r.code === 'login_expired');
}

/** The gateway's answers that mean the command may have happened. */
function uncertain(r: Refusal): boolean {
  return (
    (r.source === 'gateway' && r.code === 'outcome_unknown') ||
    (r.source === 'network' && (r.code === 'unreachable' || r.code === 'unexpected_answer'))
  );
}

export { isAfter };

/**
 * A chat as its screen shows it: its transcript's fold once the chat is open
 * (every row, from its own events), else the list's (its view, from the read
 * and the events after it).
 */
export function selectChat(
  s: Pick<ChatState, 'transcripts' | 'sessions'>,
  session: string,
): ChatSession | undefined {
  return s.transcripts[session]?.chats.sessions[session] ?? s.sessions[session];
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
    /**
     * Follows one event stream: from `spec.cursor()`, folding bursts in one
     * update, reopening after the last folded cursor when the gateway closes
     * it, while the device is signed in. `prepare` runs before each opening
     * and may refuse (it reads the list once); it is told whether this
     * follower has been stopped meanwhile. `onOpen` runs at each opening.
     */
    function follower(spec: {
      session?: string;
      cursor(): string;
      fold(events: KernelEvent[]): void;
      setStream(s: StreamState): void;
      prepare?(isStopped: () => boolean): Promise<Refusal | null>;
      onOpen?(): void;
    }): () => void {
      let stopped = false;
      let timer: ReturnType<typeof setTimeout> | undefined;
      let close: () => void = () => {};
      let backoff = FIRST_REOPEN_MS;
      let queue: KernelEvent[] = [];
      let flushScheduled = false;

      const flush = () => {
        flushScheduled = false;
        if (queue.length === 0) return;
        const events = queue;
        queue = [];
        // The gateway sends only events after the cursor; one that is not is
        // a duplicate, and folding it twice would show it twice.
        let last = spec.cursor();
        const fresh = events.filter((e) => {
          if (isAfter(e.cursor, last)) {
            last = e.cursor;
            return true;
          }
          console.warn('[mitzo] event not after the cursor', {
            stage: 'event_stream',
            code: 'duplicate_event',
            session: spec.session,
            cursor: e.cursor,
            after: last,
          });
          return false;
        });
        if (fresh.length > 0) spec.fold(fresh);
      };

      /** Opens again after a growing wait, if the device is still signed in. */
      const reopenLater = () => {
        void useSession
          .getState()
          .check()
          .then(() => {
            if (stopped || useSession.getState().auth.state !== 'signed_in') return;
            const wait = backoff;
            backoff = Math.min(wait * 2, MAX_REOPEN_MS);
            spec.setStream({ state: 'reopening', inMs: wait });
            timer = setTimeout(() => void open(), wait);
          });
      };

      const open = async () => {
        if (spec.prepare) {
          const refusal = await spec.prepare(() => stopped);
          if (stopped) return;
          if (refusal) {
            if (loginGone(refusal)) {
              useSession.getState().loginEnded(refusal);
            } else if (transient(refusal)) {
              reopenLater();
            } else {
              spec.setStream({ state: 'refused', refusal });
            }
            return;
          }
        }
        spec.setStream({ state: 'live' });
        spec.onOpen?.();
        close = openEventStream(
          spec.cursor(),
          {
            onEvent(e) {
              backoff = FIRST_REOPEN_MS;
              queue.push(e);
              if (!flushScheduled) {
                flushScheduled = true;
                schedule(flush);
              }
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
                  session: spec.session,
                  cursor: spec.cursor(),
                });
                spec.setStream({ state: 'refused', refusal: end.refusal });
                return;
              }
              // Closed by the gateway (for example, it restarted): open again
              // from the last cursor.
              reopenLater();
            },
          },
          deps.factory,
          spec.session,
        );
      };
      void open();

      return () => {
        stopped = true;
        if (timer !== undefined) clearTimeout(timer);
        close();
        flush();
      };
    }

    /**
     * Sessions whose view must be read again from the gateway. A session stays
     * here until a read of it is applied: a read that fails for a passing
     * reason, or comes back older than an event already folded, leaves it
     * here, and the next event for it, or the list's stream opening again,
     * reads it again. Only a refusal that will not pass removes it unread.
     */
    const needRead = new Set<string>();
    const reading = new Set<string>();
    async function readSession(id: string, attempt = 1): Promise<void> {
      if (reading.has(id) || !needRead.has(id)) return;
      reading.add(id);
      const r = await gateway.session(id);
      reading.delete(id);
      if (!r.ok) {
        console.warn('[mitzo] session read failed', {
          stage: 'session_read',
          source: r.refusal.source,
          code: r.refusal.code,
          session: id,
          attempt,
        });
        if (loginGone(r.refusal)) {
          needRead.clear();
          useSession.getState().loginEnded(r.refusal);
          return;
        }
        if (!transient(r.refusal)) {
          needRead.delete(id);
          return;
        }
        // The gateway's index not caught up yet (`index_behind`), or the
        // gateway or kernel unreachable: try again shortly, a bounded number
        // of times; after that it stays needed (above).
        if (attempt < SESSION_READ_ATTEMPTS) {
          setTimeout(() => void readSession(id, attempt + 1), SESSION_READ_RETRY_MS * attempt);
        }
        return;
      }
      const read = parseSessionRead(r.value.value);
      if (!read || read.view.session !== id) {
        console.warn('[mitzo] unreadable session read', {
          stage: 'session_read',
          code: 'unexpected_answer',
          session: id,
        });
        needRead.delete(id);
        return;
      }
      const chats: Chats = { sessions: get().sessions, cursor: get().cursor };
      const applied = applyRead(chats, read, r.value.cursor);
      if (applied.stale) {
        // Events for it arrived while it was read: read again now, a bounded
        // number of times; after that it stays needed (above).
        if (attempt < SESSION_READ_ATTEMPTS) void readSession(id, attempt + 1);
        return;
      }
      needRead.delete(id);
      set({ sessions: applied.chats.sessions });
    }

    /** Asks for reads of `ids`, and retries any still needed for the sessions `events` touched. */
    function readAsNeeded(ids: Iterable<string>, events: readonly KernelEvent[] = []) {
      for (const id of ids) needRead.add(id);
      const touched = new Set<string>(ids);
      for (const e of events) if (e.session !== undefined) touched.add(e.session);
      for (const id of touched) if (needRead.has(id)) void readSession(id);
    }

    /** The fullest copy of a session: its transcript's when the chat is open, else the list's. */
    const chatOf = (session: string): ChatSession | undefined => selectChat(get(), session);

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
          // A steer sent again is offered no more, however its command got
          // through (the first attempt, or "Send again" after a lost answer).
          if (key.startsWith('steer:')) {
            set((st) => ({ resentSteers: { ...st.resentSteers, [key]: true } }));
          }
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
      const s = chatOf(session);
      if (!s) {
        setAction(key, { state: 'refused', refusal: { source: 'read', code: 'unknown_session' } });
        return false;
      }
      const v = s.view;
      // A harness that cannot steer takes the message as the next turn
      // (docs/app.md section 4.9).
      if (wouldSteer(v) && v.turn && !lacks(useOpen.getState(), ownerOf(useSession.getState().kernel), session, 'steering')) {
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
    const stopTranscript = new Map<string, () => void>();
    /** How many callers keep each chat's stream open (openChat's count). */
    const transcriptOpens = new Map<string, number>();

    /** Reads the list once: the sessions, and the cursor to follow from. */
    async function readList(isStopped: () => boolean): Promise<Refusal | null> {
      if (get().listed) return null;
      const r = await gateway.sessions();
      // Another follower read the list meanwhile, or this one was stopped
      // (StrictMode, or `follow()` again while the read was out): an answer
      // from here may be older than the list now held, so it is not applied.
      if (isStopped() || get().listed) return null;
      if (!r.ok) {
        console.warn('[mitzo] sessions read failed', {
          stage: 'sessions_read',
          source: r.refusal.source,
          code: r.refusal.code,
        });
        return r.refusal;
      }
      const reads: SessionRead[] = [];
      for (const v of r.value.value) {
        const read = parseSessionRead(v);
        if (!read) {
          console.warn('[mitzo] unreadable session in the list', {
            stage: 'sessions_read',
            code: 'unexpected_answer',
          });
          return { source: 'network', code: 'unexpected_answer' };
        }
        reads.push(read);
      }
      const chats = chatsFromList(reads, r.value.cursor);
      set({ sessions: chats.sessions, cursor: chats.cursor, listed: true });
      return null;
    }

    return {
      ...EMPTY_CHATS,
      listed: false,
      stream: { state: 'idle' },
      transcripts: {},
      actions: {},
      resentSteers: {},
      askedAgain: {},

      follow() {
        stopFollowing?.();
        const stop = follower({
          cursor: () => get().cursor,
          prepare: readList,
          setStream: (stream) => set({ stream }),
          // Reads still needed when the stream went away are tried again.
          onOpen: () => {
            for (const id of needRead) void readSession(id);
          },
          fold(events) {
            const reads = new Set<string>();
            const chats = applyEvents({ sessions: get().sessions, cursor: get().cursor }, events, reads);
            set(chats);
            readAsNeeded(reads, events);
          },
        });
        const stopThis = () => {
          stop();
          if (stopFollowing === stopThis) stopFollowing = null;
        };
        stopFollowing = stopThis;
        return stopThis;
      },

      openChat(session) {
        const setTranscript = (t: Partial<Transcript>) =>
          set((s) => {
            const prev = s.transcripts[session] ?? {
              chats: { sessions: {}, cursor: 'start' },
              stream: { state: 'idle' as const },
            };
            return { transcripts: { ...s.transcripts, [session]: { ...prev, ...t } } };
          });
        if (!get().transcripts[session]) setTranscript({});
        // Every caller keeps the chat's stream open, and the last one gone
        // closes it: two Needs-you items of one chat do not replace each
        // other's follower (Centaur CEN-1708646A91D8).
        const opens = (transcriptOpens.get(session) ?? 0) + 1;
        transcriptOpens.set(session, opens);
        if (opens === 1) {
          const stop = follower({
            session,
            cursor: () => get().transcripts[session]?.chats.cursor ?? 'start',
            setStream: (stream) => setTranscript({ stream }),
            fold(events) {
              const prev = get().transcripts[session]?.chats ?? { sessions: {}, cursor: 'start' };
              setTranscript({ chats: applyEvents(prev, events) });
            },
          });
          stopTranscript.set(session, () => {
            stop();
            transcriptOpens.delete(session);
            // Nothing follows the chat any more: its log stays as folded,
            // and the stream says so instead of pretending to be live.
            setTranscript({ stream: { state: 'idle' } });
          });
        }
        let stopped = false;
        return () => {
          if (stopped) return;
          stopped = true;
          const left = (transcriptOpens.get(session) ?? 0) - 1;
          if (left > 0) {
            transcriptOpens.set(session, left);
            return;
          }
          const close = stopTranscript.get(session);
          stopTranscript.delete(session);
          close?.();
        };
      },


      async send(session, text) {
        return sendMessage(actionKey.compose(session), session, text);
      },

      async resendSteer(session, steer) {
        const key = actionKey.steer(session, steer);
        if (get().resentSteers[key]) return false;
        const s = chatOf(session);
        const i = s?.steerRows[steer];
        const row = i === undefined ? undefined : s?.items[i];
        if (row?.kind !== 'steer' || row.text === undefined) return false;
        return sendMessage(key, session, row.text);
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
        const turn = chatOf(session)?.view.turn;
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
        const v = chatOf(session)?.view;
        if (!v) {
          setAction(key, { state: 'refused', refusal: { source: 'read', code: 'unknown_session' } });
          return false;
        }
        return run(key, { method: 'session.set_mode', session, expect: v.session_revision, mode });
      },

      async askAgain(session, op, tool) {
        const key = actionKey.ask(session, op);
        // The transcript's log says whether the operation was asked about
        // before; the list's copy has no rows, so it is not enough, and it
        // is refused rather than trusted (Centaur CEN-DBCB90A14FC5). The
        // Needs-you offer waits for the same events.
        const chat = get().transcripts[session]?.chats.sessions[session];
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
      const s = chatOf(session);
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
