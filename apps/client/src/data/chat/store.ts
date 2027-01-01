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
import { follow, loginGone, transient, type FollowSpec, type StreamState } from '../follower';
import { createGateway, type Gateway, type Refusal, type Result, type TurnStart } from '../gateway';
import { useSession } from '../store';
import { steerNeedsOwner } from './describe';
import {
  applyEvents,
  applyRead,
  chatsFromList,
  EMPTY_CHATS,
  isAfter,
  parseSessionRead,
  type ChatSession,
  type Chats,
  type SessionRead,
  type SessionView,
} from './model';
import {
  applyListing,
  applyUpdate,
  askAgainId,
  canTakeBack,
  EMPTY_OUTBOX,
  finished,
  sendAgainIds,
  type Hold,
  type Outbox,
  type OutboxMessage,
  type OutboxUpdate,
  type PendingMessage,
  type StopCommandParams,
} from './outbox';

/** How often, and after how long, a failed one-session read is tried again. */
const SESSION_READ_ATTEMPTS = 3;
const SESSION_READ_RETRY_MS = 1_000;
/** How many times a post the gateway could not take yet is tried again by itself. */
const POST_ATTEMPTS = 5;

/** One command as sent: kept so that an uncertain one is sent again unchanged. */
export interface CommandEnvelope {
  id: string;
  owner: string;
  generation: number;
  /** The command's body. `session` is absent only for installation commands (`budget.set_cap`). */
  command: { method: string; session?: string } & Record<string, unknown>;
}

/**
 * A request to the gateway's outbox and stop routes, kept so that one whose
 * answer was lost is made again unchanged: each names its message, stop or
 * session, so the same request twice has one effect.
 */
export type OutboxRequest =
  | { kind: 'stop'; id: string; session: string; commands: StopCommandParams[] }
  | { kind: 'take_back'; id: string }
  | { kind: 'send'; id: string }
  | { kind: 'lift'; session: string };

/**
 * A request the gateway passes to one of the application's services. It
 * carries its own request ID, so calling it twice has one effect.
 */
export type ServiceCall = () => Promise<Result<unknown>>;

/** "Allow in this chat" is two commands. This says how far it came. */
export interface Allowing {
  tool: string;
  /** The first was recorded: the chat has the permission, whatever becomes of the request. */
  allowed: boolean;
}

/** What became of the owner's last action of one kind, until the next. */
export type Action =
  | { state: 'sending'; envelope?: CommandEnvelope }
  /** Refused: this command wrote nothing. */
  | { state: 'refused'; refusal: Refusal; allowing?: Allowing }
  /**
   * The answer was lost: it may have happened. Sending the same envelope, or
   * making the same request, again is safe.
   */
  | {
      state: 'uncertain';
      refusal: Refusal;
      envelope?: CommandEnvelope;
      request?: OutboxRequest;
      /** A request to another of the gateway's services, as `perform` was given it. */
      call?: ServiceCall;
      allowing?: Allowing;
      /** What follows once the command is known to be recorded. */
      then?: () => Promise<boolean>;
    }
  /** The kernel had nothing to change. */
  | { state: 'no_effect'; allowing?: Allowing };

/** What goes with a command beyond its own outcome. */
type After = Pick<Extract<Action, { state: 'uncertain' }>, 'allowing' | 'then'>;

/** Keys of the actions a screen shows. */
export const actionKey = {
  op: (session: string, op: string) => `op:${session}:${op}`,
  /** One of the owner's messages: taking it back, or sending it again. */
  message: (id: string) => `message:${id}`,
  /** A stop of the session, "Stop everything", or completing either. */
  stop: (session: string) => `stop:${session}`,
  /** Lifting the session's hold. */
  hold: (session: string) => `hold:${session}`,
  /** A mode change from the chat's header. */
  mode: (session: string) => `mode:${session}`,
  /**
   * A mode change from an approval card's "Switch this chat to Auto": its
   * own key, so its outcome shows on the card and the header's beside the
   * header, never one in the other's place.
   */
  modeCard: (session: string) => `mode:${session}:card`,
  /** Taking back a tool allowed in the chat. */
  tools: (session: string) => `tools:${session}`,
  /** Closing the chat from its screen. */
  close: (session: string) => `close:${session}`,
  /** "Ask again" for an approval that expired. */
  ask: (session: string, op: string) => `ask:${session}:${op}`,
  /** A Needs-you item's action, one key per item (an approval uses `op` instead). */
  needs: (item: string) => `needs:${item}`,
};

/** Whether the device's outbox has read the gateway's messages and holds. */
export type OutboxRead =
  | { state: 'idle' }
  | { state: 'read' }
  /** The last listing failed; the waiting messages shown may be out of date. */
  | { state: 'failed'; refusal: Refusal };

/** Whether a transcript has turns before its first page still to read. */
export type EarlierState =
  /** It starts at the start of the log: nothing comes before it. */
  | { state: 'none' }
  /** Earlier turns can be read ("Earlier"). */
  | { state: 'more' }
  | { state: 'loading' }
  /** The earlier page could not be read; shown with its reason. */
  | { state: 'failed'; refusal: Refusal };

/**
 * A chat's transcript: its own session's events. A long chat opens at its
 * end: the events after one of its last turn starts, on the session's read
 * (docs/app.md section 4.5). "Earlier" reads the page before, whole turns at a
 * time, and puts it in front; at the start of the log it is the fold from
 * the start.
 */
export interface Transcript {
  chats: Chats;
  stream: StreamState;
  /** Where the folded events start: `start`, or the cursor its first page was read after. */
  from: string;
  /** The session's turn starts as the gateway's index gave them when the chat opened, oldest first. */
  turns: TurnStart[];
  /** The index in `turns` of the turn the transcript's first page begins with (when `from` is not `start`). */
  first: number;
  /** The session's read the fold starts from when `from` is not `start`. */
  base?: Chats;
  /** The events folded since `from`, kept to fold again behind an earlier page (none from `start`). */
  events: KernelEvent[];
  earlier: EarlierState;
  /**
   * Read from the start of the log, not from a page: set when a page's start
   * was no longer kept (the log rotated past it), so the chat is read from
   * the oldest event still kept, as before paging.
   */
  whole?: boolean;
}

/** How many turns a page of a transcript holds: the last page on opening, and each "Earlier". */
export const PAGE_TURNS = 5;
/** The longest an earlier page's read may take before it is shown as failed. */
const PAGE_READ_TIMEOUT_MS = 30_000;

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
  /** The owner's messages and holds as the gateway records them, and this device's unsent ones. */
  outbox: Outbox;
  outboxRead: OutboxRead;
  /** The composer's text, by session: a message taken back returns here. */
  drafts: Record<string, string>;
  setDraft(session: string, text: string): void;
  /** The expired approvals (by `actionKey.ask`) the owner has asked again about. */
  askedAgain: Record<string, true>;
  /**
   * Reads the sessions (once), then follows the kernel's events after the
   * read's cursor. Returns a function that stops.
   */
  follow(): () => void;
  /**
   * Follows one chat's own events where it stopped; at its first opening, a
   * long chat from one of its last turns (its end), else from the start of
   * the log.
   */
  openChat(session: string): () => void;
  /** Reads the page of turns before the transcript's first, and puts it in front. */
  earlier(session: string): Promise<void>;
  /**
   * Puts the owner's message in this device's outbox and hands it to the
   * gateway, which sends it as a turn or a steer when the session can take
   * it (docs/app.md section 4.5). `true` once the gateway has stored it; until
   * then it is posted again, with the same ID, when the connection returns.
   */
  send(session: string, text: string): Promise<boolean>;
  /**
   * Sends the text of a steer the kernel discarded, or whose delivery is
   * unknown, again as a new message: the owner decides. Under one ID per
   * steer, so it is stored and sent once however often it is asked; one
   * taken back spends its ID, and the next ask goes under a fresh one.
   */
  sendAgain(session: string, steer: string): Promise<boolean>;
  /**
   * Takes a message that was certainly not sent back into the composer. Its
   * text returns however the device learns it was taken back, so a lost
   * answer cannot lose it.
   */
  takeBack(id: string): Promise<boolean>;
  /** Sends a message kept back by a stop, or refused, again. */
  sendKept(id: string): Promise<boolean>;
  /** Sends an uncertain action's envelope or request again, unchanged. */
  retry(key: string): Promise<boolean>;
  /** Stop: holds the session's inbox and the owner's waiting messages, and cancels its turn. */
  stop(session: string): Promise<boolean>;
  /** "Stop everything": the same hold, then a restart of the instance, so containment ends every process. */
  stopEverything(session: string): Promise<boolean>;
  /** Sends the session's recorded stop again, as made: its commands that have no answer go. */
  completeStop(session: string): Promise<boolean>;
  /** Lifts the session's hold. */
  liftHold(session: string): Promise<boolean>;
  approve(session: string, op: string): Promise<boolean>;
  reject(session: string, op: string): Promise<boolean>;
  /**
   * "Allow in this chat" (docs/app.md section 4.3): allows the waiting
   * request's tool in this chat, then approves the request. Two commands, the
   * second only once the first is recorded, so a lost connection leaves the
   * request waiting, or the tool allowed and the request still waiting.
   */
  allowInChat(session: string, op: string): Promise<boolean>;
  /** Takes back a tool allowed in the chat: its next call asks again. */
  takeBackTool(session: string, tool: string): Promise<boolean>;
  /**
   * Sends a command body as a Needs-you item gives it, under `key`, with a
   * new envelope; the same outcome, refusal and retry rules as every action.
   */
  command(key: string, command: CommandEnvelope['command']): Promise<boolean>;
  /**
   * Changes the chat's mode (docs/app.md section 4.3, "Switch this chat to
   * Auto"). The kernel then revalidates any waiting approval under it.
   */
  setMode(
    session: string,
    mode: 'ask' | 'agent' | 'auto',
    /** Where its outcome shows: `actionKey.mode` (the header, by default) or `actionKey.modeCard`. */
    key?: string,
  ): Promise<boolean>;
  /**
   * Closes the chat (`session.close` at its latest revision). The kernel
   * cancels a running turn and ends the instance; the screen shows "Closed"
   * from the kernel's `session.closed` event, not from the answer.
   */
  close(session: string): Promise<boolean>;
  /**
   * Submits one standard turn asking the agent to repeat a request whose
   * approval expired (section 4.3). Offered once for each operation.
   */
  askAgain(session: string, op: string, tool: string): Promise<boolean>;
  /**
   * Makes a service request under `key`, with the same outcome, refusal and
   * retry rules as every action.
   */
  perform(key: string, call: ServiceCall): Promise<boolean>;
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

/**
 * Whether a post refused with `r` is posted again by itself when the
 * connection returns: it did not reach the gateway, its answer was lost, or
 * the gateway could not store it yet. A post the gateway refused for its
 * content (`bad_request`, `id_reused`) is not; the owner takes it back.
 */
function postsAgain(r: Refusal): boolean {
  if (r.source === 'network') return true;
  return (
    r.source === 'gateway' &&
    ['outcome_unknown', 'store_unavailable', 'kernel_unreachable', 'not_signed_in', 'login_expired'].includes(
      r.code,
    )
  );
}

/** Whether a post refused with `r` certainly stored nothing at the gateway: it answered, with a refusal. */
function storedNothing(r: Refusal): boolean {
  return r.source === 'gateway' && r.code !== 'outcome_unknown';
}

export { isAfter };
export { MAX_REOPEN_MS, type StreamState } from '../follower';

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

/** Whether a mode change for the session is being sent, from either control. */
export function modeChanging(s: Pick<ChatState, 'actions'>, session: string): boolean {
  return (
    s.actions[actionKey.mode(session)]?.state === 'sending' ||
    s.actions[actionKey.modeCard(session)]?.state === 'sending'
  );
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

/** The envelope that sends `command` under `id`, or the refusal that stops it being sent. */
export function envelopeFor(
  command: CommandEnvelope['command'],
  id: string,
): { envelope: CommandEnvelope } | { refusal: Refusal } {
  const kernel = useSession.getState().kernel;
  if (kernel?.state !== 'connected') {
    return { refusal: { source: 'gateway', code: 'kernel_unreachable' } };
  }
  return { envelope: { id, owner: kernel.owner, generation: kernel.generation, command } };
}

export function createChatStore(deps: ChatDeps = {}) {
  const gateway = deps.gateway ?? createGateway();
  const schedule = deps.schedule ?? ((f) => setTimeout(f, 16));
  const newId = deps.newId ?? (() => crypto.randomUUID());

  return create<ChatState>()((set, get) => {
    /**
     * Follows one of the kernel's event streams (`follower.ts`): every
     * session's, or one chat's. `onConnect` runs when the stream connects, at
     * its opening and at each reconnection the EventSource makes.
     */
    function follower(
      spec: Pick<
        FollowSpec<KernelEvent>,
        'cursor' | 'fold' | 'setStream' | 'prepare' | 'onRefused' | 'onOpen'
      > & { session?: string; onConnect?(): void; onOutbox?(u: OutboxUpdate | null): void },
    ): () => void {
      let stopped = false;
      const stop = follow<KernelEvent>({
        ...spec,
        about: spec.session === undefined ? {} : { session: spec.session },
        isAfter,
        schedule,
        open: (after, on) =>
          openEventStream(
            after,
            {
              ...on,
              onStatus: (s) => useSession.getState().setKernel(s),
              onConnect: () => {
                if (!stopped) spec.onConnect?.();
              },
              onOutbox: (u) => {
                if (!stopped) spec.onOutbox?.(u);
              },
            },
            deps.factory,
            spec.session,
          ),
      });
      return () => {
        stopped = true;
        stop();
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

    /**
     * Sends one envelope and records its outcome under `key`. `after.then`
     * follows once the command is known to be recorded, at once or by a
     * retry, and then the outcome is its.
     */
    async function dispatch(key: string, envelope: CommandEnvelope, after: After = {}): Promise<boolean> {
      // One command at a time per action: a second tap while the first is
      // out sends nothing.
      if (get().actions[key]?.state === 'sending') return false;
      const allowing = after.allowing ? { allowing: after.allowing } : {};
      setAction(key, { state: 'sending', envelope });
      const r = await gateway.command(envelope);
      if (r.ok) {
        const answer = answerOf(r.value);
        const recorded = answer === 'admitted' || answer === 'duplicate';
        // Nothing to change is as good: what was asked for is so already.
        if (after.then && (recorded || answer === 'no_effect')) {
          setAction(key, null);
          return after.then();
        }
        if (recorded) {
          setAction(key, null);
          return true;
        }
        if (answer === 'no_effect') {
          setAction(key, { state: 'no_effect', ...allowing });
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
          ...after,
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
        uncertain(refusal)
          ? { state: 'uncertain', refusal, envelope, ...after }
          : { state: 'refused', refusal, ...allowing },
      );
      return false;
    }

    /**
     * The chat's policy as one copy of it has it: what `has` picks, with the
     * revision it is as of. The open chat's own copy has the revision once a
     * policy change is in its events, and otherwise the list's copy has it
     * from its read. If neither does, the session is read first.
     */
    async function policyOf<T>(
      session: string,
      stage: string,
      has: (v: SessionView) => T | undefined,
    ): Promise<{ policy: number; value: T } | { refusal: Refusal }> {
      const pick = (v: SessionView | undefined) => {
        const value = v && has(v);
        return v?.policy_revision === undefined || value === undefined
          ? undefined
          : { policy: v.policy_revision, value };
      };
      const known = pick(chatOf(session)?.view) ?? pick(get().sessions[session]?.view);
      if (known) return known;
      const unreadable: Refusal = { source: 'network', code: 'unexpected_answer' };
      const r = await gateway.session(session);
      if (!r.ok) {
        console.warn('[mitzo] session read failed', {
          stage,
          source: r.refusal.source,
          code: r.refusal.code,
          session,
        });
        if (loginGone(r.refusal)) useSession.getState().loginEnded(r.refusal);
        return { refusal: r.refusal };
      }
      const read = parseSessionRead(r.value.value);
      const picked = read?.view.session === session ? pick(read.view) : undefined;
      if (!picked) {
        console.warn('[mitzo] unreadable session read', { stage, code: unreadable.code, session });
        return { refusal: unreadable };
      }
      return picked;
    }

    async function run(
      key: string,
      command: CommandEnvelope['command'],
      after: After = {},
    ): Promise<boolean> {
      const made = envelopeFor(command, newId());
      if ('refusal' in made) {
        setAction(key, {
          state: 'refused',
          refusal: made.refusal,
          ...(after.allowing ? { allowing: after.allowing } : {}),
        });
        return false;
      }
      return dispatch(key, made.envelope, after);
    }

    /**
     * Makes `change` of the chat's allowed tools the whole list, naming the
     * policy revision of the list it changes: if that has moved, the kernel
     * refuses and no other change is lost. `true` without a command when the
     * list is so already.
     */
    async function changeTools(
      key: string,
      session: string,
      change: (tools: string[]) => string[],
      after: After = {},
    ): Promise<boolean> {
      // From the tap on, so that a second one while the chat is read does nothing.
      if (get().actions[key]?.state === 'sending') return false;
      setAction(key, { state: 'sending' });
      const shown = await policyOf(session, 'tools_change_read', (v) => v.overrides);
      setAction(key, null);
      if ('refusal' in shown) {
        setAction(key, {
          state: 'refused',
          refusal: shown.refusal,
          ...(after.allowing ? { allowing: after.allowing } : {}),
        });
        return false;
      }
      const tools = change(shown.value);
      if (tools.length === shown.value.length) return after.then ? after.then() : true;
      return run(
        key,
        { method: 'session.set_overrides', session, expect_policy: shown.policy, tools },
        after,
      );
    }

    // ---- The owner's messages and stops (docs/app.md section 4.5, slice 10) ----

    const setOutbox = (f: (o: Outbox) => Outbox) => set((s) => ({ outbox: f(s.outbox) }));

    /**
     * Which messages and holds an `outbox` event changed, and when (a count of
     * events), so a listing requested before that change does not undo it.
     * A finished message's mark is forgotten at once: it can protect nothing
     * (a listing never carries a finished message). A hold's mark lives until
     * a listing that started after the change has applied: one that started
     * before could still carry the hold, and put a lifted hold back.
     */
    let outboxEvents = 0;
    const messageChanged = new Map<string, number>();
    const holdChanged = new Map<string, number>();

    function pruneChanged() {
      const o = get().outbox;
      for (const [id, _n] of messageChanged) {
        const m = o.messages[id];
        if (!m || finished(m)) messageChanged.delete(id);
      }
    }

    /**
     * The take-backs this device has asked the gateway for, by message: the
     * text returns to the composer however the device learns the message was
     * taken back — the request's answer, an `outbox` event, or a retry — and
     * a message that finishes at the gateway without its take-back settled
     * is asked which way it went, so a lost answer cannot lose the text.
     */
    const takeBacks = new Map<string, { session: string; text: string }>();
    /**
     * The pending messages whose take-back is unresolved: no post of them
     * goes out meanwhile, so a message cannot be both taken back and sent.
     */
    const takeBacking = new Set<string>();

    /** Returns the text of every asked-for take-back that has happened, to the composer. */
    function settleTakeBacks() {
      for (const [id, t] of takeBacks) {
        const m = get().outbox.messages[id];
        if (m?.state === 'taken_back') {
          takeBacks.delete(id);
          toComposer(t.session, t.text);
        } else if (m && (m.state === 'sending' || m.state === 'steered' || m.state === 'sent')) {
          // It is going, or gone: it can no longer be taken back, and its
          // text must not come back by itself.
          takeBacks.delete(id);
        }
      }
      // A take-back of a pending message ends when the message is the
      // gateway's (its pending entry goes) or it is back in the composer.
      for (const id of takeBacking) if (!get().outbox.pending[id]) takeBacking.delete(id);
    }

    function applyChange(u: OutboxUpdate) {
      outboxEvents += 1;
      if (u.kind === 'message') messageChanged.set(u.message.id, outboxEvents);
      else holdChanged.set(u.session, outboxEvents);
      setOutbox((o) => applyUpdate(o, u));
      settleTakeBacks();
      pruneChanged();
    }

    /** A message as an answer gave it: the same as an event, which may also arrive. */
    const applyMessage = (message: OutboxMessage) => applyChange({ kind: 'message', message });
    const applyHold = (session: string, hold: Hold | null) => applyChange({ kind: 'hold', session, hold });

    /**
     * A take-back the gateway refused outright, first ask or retry: nothing
     * was taken back, and the ask is forgotten. The gateway said which side
     * a pending message is on: one it never stored is this device's alone,
     * and its text comes back at once; one it is already sending is its own
     * from here. Returns whether the text came back.
     */
    function takeBackRefused(key: string, id: string): boolean {
      const a = get().actions[key];
      if (a?.state !== 'refused') return false;
      takeBacks.delete(id);
      takeBacking.delete(id);
      const p = get().outbox.pending[id];
      const definitive =
        a.refusal.source === 'gateway' && (a.refusal.code === 'unknown_message' || a.refusal.code === 'not_waiting');
      if (definitive && p) {
        setAction(key, null);
        setOutbox((o) => {
          const { [id]: _taken, ...rest } = o.pending;
          return { ...o, pending: rest };
        });
        if (a.refusal.code === 'unknown_message') {
          toComposer(p.session, p.text);
          return true;
        }
      }
      return false;
    }

    /**
     * Asks the gateway which way a message that vanished from its listing
     * finished, and settles the take-back this device asked for: a take-back
     * already carried out answers the same message again, and one being sent
     * is refused — so the answer, not a guess, returns the text or lets it go.
     * An answer that could not be had tries again at the next listing.
     */
    async function settleTakenBack(id: string): Promise<void> {
      const key = actionKey.message(id);
      const ok = await request(key, { kind: 'take_back', id });
      if (ok) return;
      const a = get().actions[key];
      if (
        a?.state === 'refused' &&
        a.refusal.source === 'gateway' &&
        (a.refusal.code === 'unknown_message' || a.refusal.code === 'not_waiting')
      ) {
        // Definitive: taken back is impossible (it answers the same), so
        // the message went. Nothing of it shows, so the refusal is not kept.
        takeBacks.delete(id);
        setAction(key, null);
      }
    }

    let listing = false;
    let listAgain = false;
    /**
     * Lists the messages and holds (`GET /api/messages`): at every connection
     * of the stream, since `outbox` events carry no cursor, and when one could
     * not be read. One listing at a time; one asked for meanwhile follows it.
     */
    async function listOutbox(attempt = 1): Promise<void> {
      if (listing) {
        listAgain = true;
        return;
      }
      listing = true;
      const from = outboxEvents;
      const r = await gateway.messages();
      listing = false;
      if (r.ok) {
        const since = (m: Map<string, number>) =>
          new Set([...m].filter(([, n]) => n > from).map(([k]) => k));
        const changed = { messages: since(messageChanged), holds: since(holdChanged) };
        setOutbox((o) => applyListing(o, r.value, changed));
        pruneChanged();
        // A hold mark that no listing started before its change can undo is
        // forgotten; one an older listing may still be answering keeps.
        for (const [s, n] of holdChanged) if (n <= from) holdChanged.delete(s);
        // A message this device asked to take back that the listing no
        // longer has finished at the gateway — but which way, taken back or
        // sent, only the gateway can say, so it is asked: a take-back
        // already carried out answers the same message again, and one being
        // sent is refused, so the answer settles it where guessing could
        // return the text of a message that went.
        for (const id of [...takeBacks.keys()]) {
          const o = get().outbox;
          if (!o.messages[id] && !o.pending[id]) void settleTakenBack(id);
        }
        set({ outboxRead: { state: 'read' } });
      } else {
        console.warn('[mitzo] messages read failed', {
          stage: 'outbox_list',
          source: r.refusal.source,
          code: r.refusal.code,
          attempt,
        });
        set({ outboxRead: { state: 'failed', refusal: r.refusal } });
        if (loginGone(r.refusal)) {
          useSession.getState().loginEnded(r.refusal);
        } else if ((transient(r.refusal) || r.refusal.code === 'store_unavailable') && attempt < SESSION_READ_ATTEMPTS) {
          // Tried again shortly, a bounded number of times; the next
          // connection of the stream lists again in any case.
          setTimeout(() => void listOutbox(attempt + 1), SESSION_READ_RETRY_MS * attempt);
        }
      }
      if (listAgain) {
        listAgain = false;
        void listOutbox();
      }
    }

    let pendingOrder = 0;
    const posting = new Set<string>();
    /** How many times a post has been tried again by itself, by message. */
    const postAttempts = new Map<string, number>();

    /** Posts one of this device's unsent messages, under its own ID. */
    async function post(id: string): Promise<boolean> {
      const p = get().outbox.pending[id];
      if (!p || posting.has(id) || takeBacking.has(id)) return false;
      posting.add(id);
      setOutbox((o) =>
        o.pending[id]
          ? { ...o, pending: { ...o.pending, [id]: { ...o.pending[id], inFlight: true } } }
          : o,
      );
      const r = await gateway.postMessage(p.id, p.session, p.text);
      posting.delete(id);
      setOutbox((o) =>
        o.pending[id]
          ? { ...o, pending: { ...o.pending, [id]: { ...o.pending[id], inFlight: false } } }
          : o,
      );
      if (r.ok) {
        postAttempts.delete(id);
        applyMessage(r.value);
        return true;
      }
      const refusal = r.refusal;
      console.warn('[mitzo] message not stored', {
        stage: 'outbox_post',
        source: refusal.source,
        code: refusal.code,
        session: p.session,
        message: id,
      });
      if (loginGone(refusal)) useSession.getState().loginEnded(refusal);
      setOutbox((o) =>
        o.pending[id]
          ? {
              ...o,
              pending: {
                ...o.pending,
                [id]: {
                  ...o.pending[id],
                  refusal,
                  retries: postsAgain(refusal),
                  maybeStored: o.pending[id].maybeStored || !storedNothing(refusal),
                },
              },
            }
          : o,
      );
      // A post the gateway could not take yet is tried again shortly by
      // itself, a bounded number of times: the stream stays connected, so
      // its next connection cannot be waited for. The next connection
      // posts whatever still waits, and starts a fresh round of tries.
      if (postsAgain(refusal) && !loginGone(refusal) && get().outbox.pending[id]?.retries) {
        const attempt = (postAttempts.get(id) ?? 0) + 1;
        postAttempts.set(id, attempt);
        if (attempt <= POST_ATTEMPTS) {
          setTimeout(
            () => {
              const next = get().outbox.pending[id];
              if (next?.retries && !posting.has(id) && !takeBacking.has(id)) void post(id);
            },
            SESSION_READ_RETRY_MS * attempt,
          );
        }
      }
      return false;
    }

    /** Posts every unsent message that waits for the connection, in the order written. */
    function postPending() {
      postAttempts.clear();
      const waiting = Object.values(get().outbox.pending)
        .filter((p) => p.retries)
        .sort((a, b) => a.order - b.order);
      for (const p of waiting) void post(p.id);
    }

    /** Adds a message to this device's outbox and posts it. */
    function write(id: string, session: string, text: string): Promise<boolean> {
      const p: PendingMessage = {
        id,
        session,
        text,
        order: ++pendingOrder,
        retries: true,
        maybeStored: false,
      };
      setOutbox((o) => ({ ...o, pending: { ...o.pending, [id]: p } }));
      return post(id);
    }

    /** Makes one outbox request and records its outcome under `key`. */
    async function request(key: string, req: OutboxRequest): Promise<boolean> {
      if (get().actions[key]?.state === 'sending') return false;
      setAction(key, { state: 'sending' });
      let r: Result<unknown>;
      switch (req.kind) {
        case 'stop': {
          const h = await gateway.stop(req.id, req.session, req.commands);
          if (h.ok) applyHold(req.session, h.value);
          r = h;
          break;
        }
        case 'take_back':
        case 'send': {
          const m = req.kind === 'send' ? await gateway.sendMessage(req.id) : await gateway.takeBack(req.id);
          if (m.ok) applyMessage(m.value);
          r = m;
          break;
        }
        case 'lift': {
          const l = await gateway.liftHold(req.session);
          if (l.ok) applyHold(req.session, null);
          r = l;
          break;
        }
      }
      if (r.ok) {
        setAction(key, null);
        return true;
      }
      const refusal = r.refusal;
      console.warn('[mitzo] outbox request not answered', {
        stage: `outbox_${req.kind}`,
        source: refusal.source,
        code: refusal.code,
        ...('session' in req ? { session: req.session } : {}),
        ...('id' in req ? { id: req.id } : {}),
      });
      if (loginGone(refusal)) useSession.getState().loginEnded(refusal);
      setAction(
        key,
        uncertain(refusal) ? { state: 'uncertain', refusal, request: req } : { state: 'refused', refusal },
      );
      return false;
    }

    /** Returns `text` to the session's composer, after anything already written there. */
    function toComposer(session: string, text: string) {
      set((s) => {
        const have = s.drafts[session] ?? '';
        return { drafts: { ...s.drafts, [session]: have.trim() ? `${have}\n${text}` : text } };
      });
    }

    /** A stop's commands, made into envelopes; or the refusal that stops it. */
    function stopCommands(
      bodies: CommandEnvelope['command'][],
    ): { commands: StopCommandParams[] } | { refusal: Refusal } {
      const commands: StopCommandParams[] = [];
      for (const body of bodies) {
        const made = envelopeFor(body, newId());
        if ('refusal' in made) return made;
        commands.push(made.envelope);
      }
      return { commands };
    }

    async function placeStop(session: string, everything: boolean): Promise<boolean> {
      const key = actionKey.stop(session);
      if (get().actions[key]?.state === 'sending') return false;
      const v = chatOf(session)?.view;
      if (!v) {
        setAction(key, { state: 'refused', refusal: { source: 'read', code: 'unknown_session' } });
        return false;
      }
      // Stop cancels the turn, if one is live; "Stop everything" restarts the
      // instance, which ends the turn too, so that containment ends every
      // process. A restart that only stops names the instance it ends.
      const live = v.turn && v.turn.state !== 'ended' ? v.turn : undefined;
      const bodies: CommandEnvelope['command'][] = everything
        ? [{ method: 'session.restart', session, instance: v.instance }]
        : live
          ? [{ method: 'turn.cancel', session, turn: live.turn }]
          : [];
      const made = stopCommands(bodies);
      if ('refusal' in made) {
        setAction(key, { state: 'refused', refusal: made.refusal });
        return false;
      }
      return request(key, { kind: 'stop', id: newId(), session, commands: made.commands });
    }

    let stopFollowing: (() => void) | null = null;
    const stopTranscript = new Map<string, () => void>();
    /** How many callers keep each chat's stream open (openChat's count). */
    const transcriptOpens = new Map<string, number>();

    const newTranscript = (): Transcript => ({
      chats: { sessions: {}, cursor: 'start' },
      stream: { state: 'idle' },
      from: 'start',
      turns: [],
      first: 0,
      events: [],
      earlier: { state: 'none' },
    });

    function setTranscriptOf(session: string, t: Partial<Transcript>) {
      set((s) => {
        const prev = s.transcripts[session] ?? newTranscript();
        return { transcripts: { ...s.transcripts, [session]: { ...prev, ...t } } };
      });
    }

    /**
     * Before a chat's first stream: a long chat opens at its end (docs/app.md
     * section 4.5). With more than a page of turns in the gateway's index, the
     * transcript starts after the last page's first turn start, on the
     * session's read, so its state is right though its earlier events are not
     * folded. A chat with fewer turns, or one whose turns or read cannot be
     * had, is read from the start of the log, as before: never less than the
     * whole chat. A transcript that has folded anything resumes where it was.
     */
    async function positionTranscript(session: string, isStopped: () => boolean): Promise<Refusal | null> {
      const t = get().transcripts[session];
      if (t && (t.whole || t.chats.cursor !== 'start' || t.from !== 'start')) return null;
      const fallBack = (stage: string, r: Refusal) => {
        console.warn('[mitzo] transcript read from the start', {
          stage,
          source: r.source,
          code: r.code,
          session,
        });
        return loginGone(r) ? r : null;
      };
      const turns = await gateway.turns(session);
      if (isStopped()) return null;
      if (!turns.ok) return fallBack('transcript_turns', turns.refusal);
      const list = turns.value.value;
      if (list.length <= PAGE_TURNS) return null;
      const read = await gateway.session(session);
      if (isStopped()) return null;
      if (!read.ok) return fallBack('transcript_read', read.refusal);
      const parsed = parseSessionRead(read.value.value);
      if (!parsed || parsed.view.session !== session) {
        return fallBack('transcript_read', { source: 'network', code: 'unexpected_answer' });
      }
      // Events may have been folded while these were read (another caller):
      // then it resumes where it is.
      const now = get().transcripts[session];
      if (now && (now.whole || now.chats.cursor !== 'start' || now.from !== 'start')) return null;
      const first = list.length - PAGE_TURNS;
      const from = list[first].after;
      const base = applyRead({ sessions: {}, cursor: from }, parsed, from).chats;
      setTranscriptOf(session, {
        chats: base,
        base,
        from,
        turns: list,
        first,
        events: [],
        earlier: { state: 'more' },
      });
      return null;
    }

    /**
     * Reads a transcript's session again, when its fold cannot settle a flag
     * on its own (an operation from before its first page): its view only;
     * its rows stay.
     */
    async function readTranscript(session: string, attempt = 1): Promise<void> {
      const r = await gateway.session(session);
      const t = get().transcripts[session];
      if (!t) return;
      if (!r.ok) {
        console.warn('[mitzo] transcript session read failed', {
          stage: 'transcript_read',
          source: r.refusal.source,
          code: r.refusal.code,
          session,
          attempt,
        });
        if (transient(r.refusal) && attempt < SESSION_READ_ATTEMPTS) {
          setTimeout(() => void readTranscript(session, attempt + 1), SESSION_READ_RETRY_MS * attempt);
        }
        return;
      }
      const read = parseSessionRead(r.value.value);
      if (!read || read.view.session !== session) {
        console.warn('[mitzo] unreadable session read', { stage: 'transcript_read', code: 'unexpected_answer', session });
        return;
      }
      const applied = applyRead(t.chats, read, r.value.cursor);
      if (applied.stale) {
        if (attempt < SESSION_READ_ATTEMPTS) void readTranscript(session, attempt + 1);
        return;
      }
      // The stream's cursor stays: a read moves no event.
      setTranscriptOf(session, { chats: { ...applied.chats, cursor: t.chats.cursor } });
    }

    /**
     * One earlier page: the session's events after `after` and before
     * `until`, read on a stream of their own that closes at `until`.
     */
    function readPage(session: string, after: string, until: string): Promise<Result<KernelEvent[]>> {
      return new Promise((resolve) => {
        const got: KernelEvent[] = [];
        let done = false;
        let close: () => void = () => {};
        const finish = (r: Result<KernelEvent[]>) => {
          if (done) return;
          done = true;
          clearTimeout(timer);
          close();
          resolve(r);
        };
        const timer = setTimeout(
          () => finish({ ok: false, refusal: { source: 'network', code: 'unreachable' } }),
          PAGE_READ_TIMEOUT_MS,
        );
        close = openEventStream(
          after,
          {
            onEvent(e) {
              if (done) return;
              if (isAfter(until, e.cursor)) got.push(e);
              else finish({ ok: true, value: got });
            },
            onStatus: (s) => useSession.getState().setKernel(s),
            onEnd(end) {
              if (end.kind === 'login') {
                const refusal: Refusal = { source: 'gateway', code: end.code };
                useSession.getState().loginEnded(refusal);
                finish({ ok: false, refusal });
              } else if (end.kind === 'refused') {
                finish({ ok: false, refusal: end.refusal });
              } else {
                finish({ ok: false, refusal: { source: 'network', code: 'unreachable' } });
              }
            },
          },
          deps.factory,
          session,
        );
        // A stream that ended while it was being opened.
        if (done) close();
      });
    }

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
      outbox: EMPTY_OUTBOX,
      outboxRead: { state: 'idle' },
      drafts: {},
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
          // The owner's messages and holds come on this stream, every
          // session's; each connection lists them again and posts what this
          // device wrote while it could not reach the gateway.
          onConnect: () => {
            void listOutbox();
            postPending();
          },
          onOutbox: (u) => {
            if (u) applyChange(u);
            else void listOutbox();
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
        const setTranscript = (t: Partial<Transcript>) => setTranscriptOf(session, t);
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
            // At the first opening only: where a long chat's end begins.
            prepare: (isStopped) => positionTranscript(session, isStopped),
            // A page's start the log no longer keeps (the gateway's turn
            // starts outlive a rotation): read the chat from the oldest event
            // still kept instead, as before paging, never an empty chat.
            onRefused(refusal) {
              const t = get().transcripts[session];
              if (refusal.code !== 'history_rotated' || !t || t.from === 'start') return false;
              console.warn('[mitzo] transcript page rotated out; read from the start', {
                stage: 'transcript_page',
                code: refusal.code,
                session,
                from: t.from,
              });
              setTranscript({ ...newTranscript(), stream: t.stream, whole: true });
              return true;
            },
            fold(events) {
              const prev = get().transcripts[session] ?? newTranscript();
              const reads = new Set<string>();
              setTranscript({
                chats: applyEvents(prev.chats, events, reads),
                // From the start nothing is put in front later, so nothing is kept.
                events: prev.from === 'start' ? [] : [...prev.events, ...events],
              });
              // A chat read from a page, or from a log that rotated past its
              // opening, settles its view from the session's read.
              if ((prev.from !== 'start' || prev.whole) && reads.has(session)) void readTranscript(session);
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

      async earlier(session) {
        const t = get().transcripts[session];
        if (!t || t.from === 'start' || t.earlier.state === 'loading') return;
        const target = t.turns[t.first]?.at;
        if (target === undefined) return;
        // Whole turns: the page before begins at a turn start, or at the start
        // of the log, which also holds what came before the first turn.
        const next = t.first - PAGE_TURNS;
        const after = next <= 0 ? 'start' : t.turns[next].after;
        setTranscriptOf(session, { earlier: { state: 'loading' } });
        const page = await readPage(session, after, target);
        const cur = get().transcripts[session];
        if (!cur || cur.from !== t.from) return;
        if (!page.ok) {
          console.warn('[mitzo] earlier page read failed', {
            stage: 'transcript_page',
            source: page.refusal.source,
            code: page.refusal.code,
            session,
            after,
          });
          setTranscriptOf(session, { earlier: { state: 'failed', refusal: page.refusal } });
          return;
        }
        const events = [...page.value, ...cur.events];
        const reads = new Set<string>();
        // At the start of the log the transcript is the fold from the start,
        // exactly as a chat that opened there; otherwise it is folded again on
        // the session's read, the earlier page first.
        const folded =
          after === 'start'
            ? applyEvents(EMPTY_CHATS, events, reads)
            : applyEvents(cur.base ?? EMPTY_CHATS, events, reads);
        // Every event here is at or before the stream's cursor, which stays.
        const chats = { ...folded, cursor: cur.chats.cursor };
        setTranscriptOf(session, {
          chats,
          from: after,
          first: Math.max(next, 0),
          events: after === 'start' ? [] : events,
          earlier: after === 'start' ? { state: 'none' } : { state: 'more' },
          ...(after === 'start' ? { base: undefined } : {}),
        });
        // Also from the start: a log that has rotated no longer holds the
        // session's opening, so the fold alone cannot settle its view.
        if (reads.has(session)) void readTranscript(session);
      },


      setDraft(session, text) {
        set((s) => ({ drafts: { ...s.drafts, [session]: text } }));
      },

      async send(session, text) {
        if (!text.trim()) return false;
        return write(newId(), session, text);
      },

      async sendAgain(session, steer) {
        const s = chatOf(session);
        const i = s?.steerRows[steer];
        const row = i === undefined ? undefined : s?.items[i];
        // One not delivered the gateway sends as the next turn by itself;
        // only one discarded, or whose delivery is unknown, goes again when
        // the owner asks (docs/app.md section 4.5).
        if (row?.kind !== 'steer' || row.text === undefined || !steerNeedsOwner(row.status)) {
          return false;
        }
        for (const id of sendAgainIds(session, steer)) {
          const outbox = get().outbox;
          // Asked already, here or on another device: the gateway has it
          // once. One taken back spent its ID; the next ask is a new
          // message under the next.
          if (outbox.pending[id]) return false;
          const m = outbox.messages[id];
          if (m) {
            if (m.state !== 'taken_back') return false;
            continue;
          }
          const ok = await write(id, session, row.text);
          if (!ok) return false;
          // The gateway may know this ID already — asked, and taken back,
          // on another device — and the post's answer says so: that ID is
          // spent, and the ask goes under the next.
          const sent = get().outbox.messages[id];
          if (!sent || sent.state !== 'taken_back') return true;
        }
        return false;
      },

      async takeBack(id) {
        const { messages, pending } = get().outbox;
        const p = pending[id];
        // A post of it is out, or its take-back is unresolved: its answer
        // decides first.
        if (posting.has(id) || takeBacking.has(id)) return false;
        // Every post of it was refused by the gateway with nothing stored:
        // it is this device's alone, and comes back at once.
        if (p && !p.maybeStored) {
          setOutbox((o) => {
            const { [id]: _taken, ...rest } = o.pending;
            return { ...o, pending: rest };
          });
          toComposer(p.session, p.text);
          return true;
        }
        const m = messages[id];
        if (!p && (!m || !canTakeBack(m))) return false;
        const session = m?.session ?? p?.session;
        const text = m?.text ?? p?.text;
        if (session === undefined || text === undefined) return false;
        // While its take-back is unresolved no post of it goes out, so it
        // cannot be both taken back and sent; and the text returns to the
        // composer however the device learns it was taken back.
        if (p) {
          takeBacking.add(id);
          setOutbox((o) =>
            o.pending[id]
              ? { ...o, pending: { ...o.pending, [id]: { ...o.pending[id], retries: false } } }
              : o,
          );
        }
        takeBacks.set(id, { session, text });
        const key = actionKey.message(id);
        const ok = await request(key, { kind: 'take_back', id });
        // The gateway refused outright: nothing was taken back, and it said
        // which side of a pending message it is on.
        if (!ok && takeBackRefused(key, id)) return true;
        return ok;
      },

      async sendKept(id) {
        return request(actionKey.message(id), { kind: 'send', id });
      },

      async retry(key) {
        const a = get().actions[key];
        if (a?.state !== 'uncertain') return false;
        if (a.request) {
          const req = a.request;
          const ok = await request(key, req);
          // The gateway refused outright: nothing was taken back, and it
          // said which side of a pending message it is on.
          if (req.kind === 'take_back' && !ok && takeBackRefused(key, req.id)) return true;
          return ok;
        }
        if (a.call) return get().perform(key, a.call);
        return a.envelope
          ? dispatch(key, a.envelope, { allowing: a.allowing, then: a.then })
          : false;
      },

      async perform(key, call) {
        if (get().actions[key]?.state === 'sending') return false;
        setAction(key, { state: 'sending' });
        const r = await call();
        if (r.ok) {
          setAction(key, null);
          return true;
        }
        const { refusal } = r;
        console.warn('[mitzo] service request not answered', {
          stage: 'service_request',
          action: key,
          source: refusal.source,
          code: refusal.code,
        });
        if (loginGone(refusal)) useSession.getState().loginEnded(refusal);
        setAction(key, uncertain(refusal) ? { state: 'uncertain', refusal, call } : { state: 'refused', refusal });
        return false;
      },

      async stop(session) {
        return placeStop(session, false);
      },

      async stopEverything(session) {
        return placeStop(session, true);
      },

      async completeStop(session) {
        const h = get().outbox.holds[session];
        if (!h) return false;
        return request(actionKey.stop(session), {
          kind: 'stop',
          id: h.stop,
          session,
          commands: h.commands.map((c) => c.params),
        });
      },

      async liftHold(session) {
        return request(actionKey.hold(session), { kind: 'lift', session });
      },

      async approve(session, op) {
        return answer(session, op, 'op.approve');
      },

      async reject(session, op) {
        return answer(session, op, 'op.reject');
      },

      async allowInChat(session, op) {
        const key = actionKey.op(session, op);
        const tool = waiting(session, op)?.tool;
        // Gone already: nothing is allowed by a card that is out of date.
        if (tool === undefined) return answer(session, op, 'op.approve');
        return changeTools(
          key,
          session,
          (tools) => (tools.includes(tool) ? tools : [...tools, tool]),
          {
            allowing: { tool, allowed: false },
            then: () => answer(session, op, 'op.approve', { tool, allowed: true }),
          },
        );
      },

      async takeBackTool(session, tool) {
        return changeTools(actionKey.tools(session), session, (tools) =>
          tools.filter((t) => t !== tool),
        );
      },

      async command(key, command) {
        return run(key, command);
      },

      async setMode(session, mode, key = actionKey.mode(session)) {
        const v = chatOf(session)?.view;
        if (!v) {
          setAction(key, { state: 'refused', refusal: { source: 'read', code: 'unknown_session' } });
          return false;
        }
        // The revision of the mode the owner was shown. If the copy that has
        // it shows another mode, the owner chose from an old screen, and the
        // change is refused here as the kernel would refuse it.
        const shown = await policyOf(session, 'mode_change_read', (w) => w.mode);
        if ('refusal' in shown || shown.value !== v.mode) {
          const refusal: Refusal =
            'refusal' in shown ? shown.refusal : { source: 'command', code: 'stale' };
          setAction(key, { state: 'refused', refusal });
          return false;
        }
        return run(key, {
          method: 'session.set_mode',
          session,
          expect_policy: shown.policy,
          mode,
        });
      },

      async close(session) {
        const key = actionKey.close(session);
        const v = chatOf(session)?.view;
        if (!v) {
          setAction(key, { state: 'refused', refusal: { source: 'read', code: 'unknown_session' } });
          return false;
        }
        return run(key, { method: 'session.close', session, expect: v.session_revision });
      },

      async askAgain(session, op, tool) {
        const key = actionKey.ask(session, op);
        // The transcript's log says whether the operation was asked about
        // before; the list's copy has no rows, so it is not enough, and it
        // is refused rather than trusted (Centaur CEN-DBCB90A14FC5). The
        // Needs-you offer waits for the same events.
        const chat = get().transcripts[session]?.chats.sessions[session];
        if (get().askedAgain[key] || (chat && wasAskedAgain(chat, op, tool))) return false;
        // Ask again is the owner writing, so it goes to the outbox like
        // every other write (Centaur CEN-15A381A70364): stored once under an
        // ID made from its operation, lifting a stop's hold, in its turn
        // behind waiting messages — not straight to the kernel, which a hold
        // would not stop.
        const id = askAgainId(session, op);
        const outbox = get().outbox;
        // An ask already on its way, or already stored: the gateway has it
        // once, and its row says what became of it.
        if (outbox.pending[id] || outbox.messages[id]) return false;
        const ok = await write(id, session, askAgainPrompt(tool, op));
        // The ask is underway even when its answer was lost: the offer goes,
        // and the outbox's row carries the message from here.
        if (ok || get().outbox.pending[id]) {
          set((st) => ({ askedAgain: { ...st.askedAgain, [key]: true } }));
        }
        return ok;
      },

      dismiss(key) {
        setAction(key, null);
      },
    };

    /** The request `op`, if it waits for the owner. */
    function waiting(session: string, op: string) {
      const s = chatOf(session);
      const i = s?.opRows[op];
      const row = i === undefined ? undefined : s?.items[i];
      return row?.kind === 'op' && row.approval ? { tool: row.tool, approval: row.approval.id } : undefined;
    }

    async function answer(
      session: string,
      op: string,
      method: 'op.approve' | 'op.reject',
      allowing?: Allowing,
    ) {
      const key = actionKey.op(session, op);
      const after = allowing ? { allowing } : {};
      const row = waiting(session, op);
      if (!row) {
        setAction(key, { state: 'refused', refusal: { source: 'command', code: 'stale' }, ...after });
        return false;
      }
      return run(key, { method, session, op, approval: row.approval }, after);
    }
  });
}

/** The app's chat controller. */
export const useChat = createChatStore();
