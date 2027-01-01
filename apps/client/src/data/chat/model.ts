// The chats as the kernel's events describe them. A pure fold: `applyEvent`
// takes the state and one event and returns the next state, sharing every
// part the event did not touch. So a screen that selects one session, or one
// transcript row, re-renders only when that part changed (FE-03, FE-05).
//
// The session view is typed as `session_view` in the kernel's current-state
// reads (`sessions.list`, `session.state`). Until the gateway serves those
// reads, the view is folded from the log here; the fields mean the same.

import type { KernelEvent } from '../events';

export type Mode = 'ask' | 'agent' | 'auto';

export type SessionState =
  | 'opening'
  | 'open'
  | 'stopping'
  | 'quiesced'
  | 'unavailable'
  | 'closed'
  | 'abandoned';

export type TurnState = 'waiting' | 'running' | 'cancelling' | 'ended';

/** The members of the kernel's `session_view` that the chat screens use. */
export interface SessionView {
  session: string;
  state: SessionState;
  unavailable_reason?: string;
  /** What the next command names as `expect`. */
  session_revision: number;
  /** The newest harness instance. */
  instance: number;
  /** The current turn, if there is one. */
  turn?: { turn: string; state: TurnState };
  steer_pending: boolean;
  mode: Mode;
  /**
   * What a change of mode names as `expect_policy`. Absent until a read or a
   * policy change gives it: `session.opening` does not carry it, and a
   * revocation moves it without saying to what.
   */
  policy_revision?: number;
  awaiting_approval: boolean;
  outcome_unknown: boolean;
  /** The session's budget, in requests. Unknown until the gateway's read. */
  budget?: number;
  /** What it has spent of it, in requests. Unknown until the gateway's read or a count. */
  spent?: number;
}

/** What became of a steer, from the kernel's record (docs/app.md section 4.5). */
export type SteerStatus =
  | 'accepted'
  | 'written'
  | 'taken'
  | 'became_turn'
  | 'not_delivered'
  | 'discarded'
  | 'delivery_unknown';

export type OpStatus =
  | 'proposed'
  | 'awaiting_approval'
  | 'dispatching'
  | 'completed'
  | 'failed'
  | 'denied'
  | 'cancelled'
  | 'interrupted'
  | 'outcome_unknown'
  | 'unknown_acknowledged'
  | 'reconciled';

/** One row of a transcript. `key` is the cursor of the event that made it. */
export type TranscriptItem =
  | {
      kind: 'input';
      key: string;
      turn: string;
      origin: string;
      /** Absent when the reader may not read content. */
      text?: string;
      at: number;
      started: boolean;
      /** The ID of the command that made it: `gw.<message>.<n>` for one the gateway sent for the owner. */
      command?: string;
    }
  | {
      kind: 'steer';
      key: string;
      steer: string;
      turn: string;
      origin: string;
      text?: string;
      at: number;
      status: SteerStatus;
      cause?: string;
      /** The ID of the command that made it. */
      command?: string;
    }
  | {
      kind: 'content';
      key: string;
      turn: string;
      /** Open set: assistant, tool_use, tool_result, usage, compaction, or newer. */
      contentKind: string;
      body?: unknown;
      op?: string;
      at: number;
    }
  | {
      kind: 'op';
      key: string;
      op: string;
      /** Its turn. A write to GitHub made while no turn ran has none. */
      turn?: string;
      tool: string;
      native: boolean;
      effectful: boolean;
      /** What it asks to do, whole. For a write to GitHub, what it does and its text. */
      arguments?: unknown;
      /** A write to GitHub, which the session's relay holds. */
      write?: true;
      status: OpStatus;
      /** Set while the operation waits for the owner. */
      approval?: { id: string; expiresAt: number };
      /** The result's content, when the reader may read it. */
      result?: unknown;
      /** Why it was denied, cancelled or is unknown. */
      reason?: string;
      at: number;
    }
  | { kind: 'turn_end'; key: string; turn: string; reason: string; at: number }
  | {
      kind: 'notice';
      key: string;
      /** The event type, for example `session.stopping`. */
      type: string;
      detail?: string;
      at: number;
    }
  | { kind: 'unknown'; key: string; type: string; at: number };

export interface ChatSession {
  view: SessionView;
  openedBy: string;
  openedAt: number;
  /** When the session's latest event was written. */
  lastAt: number;
  /** When the owner last wrote to it, or opened it, for the list's order. */
  lastOwnerInputAt: number;
  /** The owner has written in it, as far as this client knows: then it is a chat, not a run. */
  ownerWrote?: boolean;
  /** Its latest input, whoever wrote it, or turn's end; 0 if neither is known. */
  lastActivityAt: number;
  /**
   * Set when the session is a service's background run, which the Pipelines
   * tab lists and the chat list leaves out. The gateway decides
   * (`apps/gateway/src/chats.rs`), so it is known only from its reads; an
   * input of the owner's makes the session a chat at once.
   */
  run?: { service: string };
  /** The first line of its first input, the fallback name (section 4.4). */
  firstLine?: string;
  items: TranscriptItem[];
  /** Index in `items` of each operation's row. */
  opRows: Record<string, number>;
  /** Index in `items` of each steer's row. */
  steerRows: Record<string, number>;
  /** Index in `items` of each turn's input row. */
  inputRows: Record<string, number>;
  /** Index in `items` of the input or steer row each command made. */
  commandRows: Record<string, number>;
  /** How many operations are awaiting approval, and how many are outcome_unknown. */
  opsAwaiting: number;
  opsUnknown: number;
  /** The cursor of the latest event folded into this session. */
  lastCursor: string;
  /** The session's name and where it came from, from the gateway's read (section 4.4). */
  name?: string;
  nameSource?: string;
  /** An input made this client ask the gateway for the session's name once. */
  nameAsked?: boolean;
  /** A service's input made this client ask the gateway once whether the session is a run. */
  runAsked?: boolean;
  /**
   * The session was first read from the gateway's current state, not folded
   * from its opening: operations from before the read are not in `opRows`, so
   * the view's approval and outcome flags come from reads, not from counts.
   */
  fromRead?: boolean;
}

export interface Chats {
  sessions: Record<string, ChatSession>;
  /** The cursor of the last event folded in. */
  cursor: string;
}

export const EMPTY_CHATS: Chats = { sessions: {}, cursor: 'start' };

type Data = Record<string, unknown>;

const str = (v: unknown): string | undefined => (typeof v === 'string' ? v : undefined);
const num = (v: unknown): number | undefined => (typeof v === 'number' ? v : undefined);

function dataOf(e: KernelEvent): { data: Data; at: number; command?: string } {
  const raw = (typeof e.raw === 'object' && e.raw !== null ? e.raw : {}) as Data;
  const data = (typeof raw.data === 'object' && raw.data !== null ? raw.data : {}) as Data;
  const command = str(raw.command_id);
  return { data, at: num(raw.at) ?? 0, ...(command ? { command } : {}) };
}

function contentOf(data: Data): Data | undefined {
  return typeof data.content === 'object' && data.content !== null
    ? (data.content as Data)
    : undefined;
}

/**
 * What an operation asks to do. A write's is what it does and the text it
 * carries, and is not there at all unless both are: half a request is never
 * shown as the whole of it.
 */
function requestOf(content: Data | undefined, isWrite: boolean): unknown {
  if (!content || !('arguments' in content)) return undefined;
  if (!isWrite) return content.arguments;
  if (typeof content.write !== 'object' || content.write === null) return undefined;
  return { ...content.write, text: content.arguments };
}

function firstLineOf(text: string | undefined): string | undefined {
  const line = text
    ?.split('\n')
    .map((l) => l.trim())
    .find((l) => l.length > 0);
  if (!line) return undefined;
  return line.length > 80 ? `${line.slice(0, 79)}…` : line;
}

const MODES = new Set<string>(['ask', 'agent', 'auto']);

function newSession(id: string, data: Data, at: number, revision: number): ChatSession {
  const mode = str(data.mode);
  return {
    view: {
      session: id,
      state: 'opening',
      session_revision: revision,
      instance: num(data.instance) ?? 0,
      steer_pending: false,
      mode: mode && MODES.has(mode) ? (mode as Mode) : 'ask',
      awaiting_approval: false,
      outcome_unknown: false,
    },
    openedBy: str(data.opened_by) ?? 'owner',
    openedAt: at,
    lastAt: at,
    lastOwnerInputAt: at,
    lastActivityAt: 0,
    items: [],
    opRows: {},
    steerRows: {},
    inputRows: {},
    commandRows: {},
    opsAwaiting: 0,
    opsUnknown: 0,
    lastCursor: 'start',
  };
}

type RowMap = 'opRows' | 'steerRows' | 'inputRows' | 'commandRows';

/**
 * A copy of a session that may be changed. Its array and maps are copied the
 * first time they are written and then changed in place, so a draft that
 * folds a burst of events copies each once (not once per event).
 */
class Draft {
  readonly s: ChatSession;
  private copied = new Set<'items' | RowMap>();
  /** Set when this session's view should be read again from the gateway. */
  needsRead = false;
  constructor(prev: ChatSession) {
    this.s = { ...prev, view: { ...prev.view } };
  }
  private items(): TranscriptItem[] {
    if (!this.copied.has('items')) {
      this.s.items = [...this.s.items];
      this.copied.add('items');
    }
    return this.s.items;
  }
  push(item: TranscriptItem, index?: { map: RowMap; id: string }) {
    const items = this.items();
    items.push(item);
    if (index) this.index(index.map, index.id, items.length - 1);
    if ((item.kind === 'input' || item.kind === 'steer') && item.command) {
      this.index('commandRows', item.command, items.length - 1);
    }
  }
  index(map: RowMap, id: string, i: number) {
    if (!this.copied.has(map)) {
      this.s[map] = { ...this.s[map] };
      this.copied.add(map);
    }
    this.s[map][id] = i;
  }
  /** Replaces the row at `i` with `update(row)`, if there is one of `kind`. */
  update<K extends TranscriptItem['kind']>(
    i: number | undefined,
    kind: K,
    update: (row: Extract<TranscriptItem, { kind: K }>) => Extract<TranscriptItem, { kind: K }>,
  ): boolean {
    if (i === undefined) return false;
    const row = this.s.items[i];
    if (!row || row.kind !== kind) return false;
    const next: TranscriptItem = update(row as Extract<TranscriptItem, { kind: K }>);
    this.items()[i] = next;
    if (row.kind === 'op' && next.kind === 'op') this.countOp(row.status, next.status);
    return true;
  }
  /** Keeps the counts of waiting and unknown operations, and the view's flags, as a row moves. */
  private countOp(from: OpStatus, to: OpStatus) {
    const s = this.s;
    if (from === 'awaiting_approval') s.opsAwaiting -= 1;
    if (from === 'outcome_unknown') s.opsUnknown -= 1;
    if (to === 'awaiting_approval') s.opsAwaiting += 1;
    if (to === 'outcome_unknown') s.opsUnknown += 1;
    if (!s.fromRead) {
      s.view.awaiting_approval = s.opsAwaiting > 0;
      s.view.outcome_unknown = s.opsUnknown > 0;
      return;
    }
    // Operations from before the read may still wait: a flag is set at once,
    // and cleared only by reading the session again.
    if (to === 'awaiting_approval') s.view.awaiting_approval = true;
    if (to === 'outcome_unknown') s.view.outcome_unknown = true;
    if (from === 'awaiting_approval' || from === 'outcome_unknown') this.needsRead = true;
  }
  /** An event about an operation this session has no row for. */
  unknownOp() {
    if (this.s.fromRead) this.needsRead = true;
  }
}

/** An input arrived in `s`: when, and what it changes if the owner wrote it. */
function inputArrived(s: ChatSession, origin: string, at: number) {
  s.lastActivityAt = Math.max(s.lastActivityAt, at);
  if (origin !== 'owner') return;
  s.lastOwnerInputAt = at;
  s.ownerWrote = true;
  delete s.run;
}

const STEER_OUTCOMES: Record<string, SteerStatus> = {
  'steer.written': 'written',
  'steer.taken': 'taken',
  'steer.became_turn': 'became_turn',
  'steer.not_delivered': 'not_delivered',
  'steer.discarded': 'discarded',
  'steer.delivery_unknown': 'delivery_unknown',
};

const OP_OUTCOMES: Record<string, OpStatus> = {
  'op.dispatching': 'dispatching',
  'op.completed': 'completed',
  'op.failed': 'failed',
  'op.denied': 'denied',
  'op.cancelled': 'cancelled',
  'op.interrupted': 'interrupted',
  'op.outcome_unknown': 'outcome_unknown',
  'op.unknown_acknowledged': 'unknown_acknowledged',
  'op.reconciled': 'reconciled',
};

/** Session events that change the session's state and are shown as a line. */
const SESSION_STATES: Record<string, SessionState> = {
  'session.stopping': 'stopping',
  'session.quiesced': 'quiesced',
  'session.unavailable': 'unavailable',
  'session.closed': 'closed',
  'session.abandoned': 'abandoned',
};

/** Session events shown as a line in the transcript, with no state of their own here. */
const SESSION_NOTICES = new Set([
  'session.close_requested',
  'session.restart_requested',
  'session.overrides_changed',
  'grant.revoked',
  'budget.refused',
  'relay.upstream_refused',
  'adapter.protocol_violation',
]);

function applyToSession(d: Draft, e: KernelEvent, data: Data, at: number, command?: string) {
  const s = d.s;
  const v = s.view;
  const turn = str(data.turn);
  switch (e.type) {
    case 'session.overrides_changed':
      v.policy_revision = num(data.policy_revision);
      break;
    case 'grant.revoked':
      delete v.policy_revision;
      break;
  }
  switch (e.type) {
    case 'session.open':
      v.state = 'open';
      v.instance = num(data.instance) ?? v.instance;
      delete v.unavailable_reason;
      return;
    case 'session.mode_changed': {
      const mode = str(data.mode);
      if (mode && MODES.has(mode)) v.mode = mode as Mode;
      v.policy_revision = num(data.policy_revision);
      d.push({ kind: 'notice', key: e.cursor, type: e.type, detail: mode, at });
      return;
    }
    case 'turn.waiting':
    case 'turn.started': {
      if (!turn) return;
      v.turn = { turn, state: e.type === 'turn.started' ? 'running' : 'waiting' };
      const started = e.type === 'turn.started';
      const row = s.inputRows[turn];
      if (row !== undefined) {
        // A turn made from a steer points at the steer's row, which shows it.
        d.update(row, 'input', (r) => ({ ...r, started: r.started || started }));
        return;
      }
      const fromSteer = str(data.from_steer);
      if (fromSteer && s.steerRows[fromSteer] !== undefined) {
        d.index('inputRows', turn, s.steerRows[fromSteer]);
        return;
      }
      const text = str(contentOf(data)?.prompt);
      const origin = str(data.origin) ?? 'owner';
      inputArrived(s, origin, at);
      if (s.firstLine === undefined) s.firstLine = firstLineOf(text);
      // A session named only by its number may now have a name: the gateway
      // names it from the first input with a non-empty line, so read it
      // again (section 4.4: one naming function). Once per session: "number"
      // can be permanent, after a rebuilt index.
      if (
        (s.nameSource === undefined || s.nameSource === 'number') &&
        !s.nameAsked &&
        firstLineOf(text) !== undefined
      ) {
        s.nameAsked = true;
        d.needsRead = true;
      }
      // A service wrote in a session not known as a run, and the owner has
      // not: only the gateway can tell which it is, so read it again, once.
      if (origin !== 'owner' && !s.run && !s.ownerWrote && !s.runAsked) {
        s.runAsked = true;
        d.needsRead = true;
      }
      d.push(
        {
          kind: 'input',
          key: e.cursor,
          turn,
          origin,
          ...(text !== undefined ? { text } : {}),
          at,
          started,
          ...(command ? { command } : {}),
        },
        { map: 'inputRows', id: turn },
      );
      return;
    }
    case 'turn.cancelling':
      if (turn && v.turn?.turn === turn) v.turn = { turn, state: 'cancelling' };
      return;
    case 'turn.ended':
      if (!turn) return;
      s.lastActivityAt = Math.max(s.lastActivityAt, at);
      if (v.turn?.turn === turn) v.turn = { turn, state: 'ended' };
      d.push({ kind: 'turn_end', key: e.cursor, turn, reason: str(data.reason) ?? 'completed', at });
      return;
    case 'turn.steer': {
      const steer = str(data.steer);
      if (!steer || !turn) return;
      v.steer_pending = true;
      const text = str(contentOf(data)?.text);
      const origin = str(data.origin) ?? 'owner';
      inputArrived(s, origin, at);
      d.push(
        {
          kind: 'steer',
          key: e.cursor,
          steer,
          turn,
          origin,
          ...(text !== undefined ? { text } : {}),
          at,
          status: 'accepted',
          ...(command ? { command } : {}),
        },
        { map: 'steerRows', id: steer },
      );
      return;
    }
    case 'turn.content': {
      if (!turn) return;
      const op = str(data.op);
      const body = contentOf(data)?.body;
      d.push({
        kind: 'content',
        key: e.cursor,
        turn,
        contentKind: str(data.kind) ?? '(none)',
        ...(body !== undefined ? { body } : {}),
        ...(op ? { op } : {}),
        at,
      });
      return;
    }
    case 'op.proposed': {
      const op = str(data.op);
      // A write belongs to its session: only a tool call always has a turn.
      const isWrite = data.kind === 'relay';
      if (!op || (!turn && !isWrite)) return;
      const args = requestOf(contentOf(data), isWrite);
      d.push(
        {
          kind: 'op',
          key: e.cursor,
          op,
          ...(turn ? { turn } : {}),
          tool: str(data.tool) ?? '(unnamed tool)',
          native: data.kind === 'native',
          effectful: data.class === 'effectful',
          ...(args === undefined ? {} : { arguments: args }),
          ...(isWrite ? { write: true as const } : {}),
          status: 'proposed',
          at,
        },
        { map: 'opRows', id: op },
      );
      return;
    }
    case 'op.awaiting_approval': {
      const op = str(data.op);
      const approval = str(data.approval);
      if (!op || !approval) return;
      const known = d.update(s.opRows[op], 'op', (r) => ({
        ...r,
        status: 'awaiting_approval',
        approval: { id: approval, expiresAt: num(data.expires_at) ?? 0 },
      }));
      if (!known) {
        // Proposed before this client read the session: it waits all the same.
        if (s.fromRead) v.awaiting_approval = true;
        d.unknownOp();
      }
      return;
    }
  }
  if (e.type === 'budget.session') {
    v.budget = num(data.value) ?? v.budget;
    return;
  }
  if (e.type === 'budget.count') {
    // Written every few requests: a read may already know a later count.
    v.spent = Math.max(v.spent ?? 0, num(data.session_count) ?? 0);
    return;
  }
  if (Object.hasOwn(STEER_OUTCOMES, e.type)) {
    const steer = str(data.steer);
    if (!steer) return;
    const status = STEER_OUTCOMES[e.type];
    // Pending from acceptance until it is read, discarded or not delivered.
    if (status !== 'written') v.steer_pending = false;
    const cause = str(data.cause);
    const newTurn = str(data.new_turn);
    const row = s.steerRows[steer];
    if (newTurn && row !== undefined && s.inputRows[newTurn] === undefined) {
      d.index('inputRows', newTurn, row);
    }
    d.update(row, 'steer', (r) => ({ ...r, status, ...(cause ? { cause } : {}) }));
    return;
  }
  if (Object.hasOwn(OP_OUTCOMES, e.type)) {
    const op = str(data.op);
    if (!op) return;
    const status = OP_OUTCOMES[e.type];
    const content = contentOf(data);
    const reason = str(data.reason) ?? str(data.cause);
    const known = d.update(s.opRows[op], 'op', (r) => {
      const { approval: _answered, ...rest } = r;
      return {
        ...rest,
        status,
        ...(content && 'result' in content ? { result: content.result } : {}),
        ...(reason ? { reason } : {}),
      };
    });
    if (!known) d.unknownOp();
    return;
  }
  if (Object.hasOwn(SESSION_STATES, e.type)) {
    v.state = SESSION_STATES[e.type];
    if (e.type === 'session.unavailable') v.unavailable_reason = str(data.reason);
    else delete v.unavailable_reason;
    d.push({
      kind: 'notice',
      key: e.cursor,
      type: e.type,
      detail: str(data.cause) ?? str(data.reason),
      at,
    });
    return;
  }
  if (SESSION_NOTICES.has(e.type)) {
    d.push({ kind: 'notice', key: e.cursor, type: e.type, detail: str(data.reason), at });
    return;
  }
  if (!e.known) d.push({ kind: 'unknown', key: e.cursor, type: e.type, at });
  // Every other known session event (served names, op queries,
  // credential issues, clean-up) changes nothing the chat screens show.
}

/**
 * A launch of an existing session: the kernel writes `session.opening` for
 * every new instance (a restart, or writing to a stopped chat). The chat and
 * its transcript stay; only the launch's fields change.
 */
function relaunch(d: Draft, e: KernelEvent, data: Data, at: number) {
  const v = d.s.view;
  v.state = 'opening';
  v.instance = num(data.instance) ?? v.instance;
  const mode = str(data.mode);
  if (mode && MODES.has(mode)) v.mode = mode as Mode;
  delete v.unavailable_reason;
  d.push({ kind: 'notice', key: e.cursor, type: e.type, at });
}

/**
 * The state after `events`, in order. Sessions no event touched keep their
 * identity. `reads` collects the sessions whose view should be read again from
 * the gateway: an event this fold cannot settle on its own (an operation from
 * before the session was read, a flag that may have cleared, a name not yet
 * known, or a session it has not seen).
 */
export function applyEvents(
  state: Chats,
  events: readonly KernelEvent[],
  reads?: Set<string>,
): Chats {
  if (events.length === 0) return state;
  // One draft per session for the whole burst, so each session's rows are
  // copied once however many of its events arrive together.
  const drafts = new Map<string, Draft>();
  let cursor = state.cursor;
  for (const e of events) {
    cursor = e.cursor;
    const id = e.session;
    if (id === undefined) continue;
    const { data, at, command } = dataOf(e);
    let d = drafts.get(id);
    const prev = d?.s ?? state.sessions[id];
    if (!prev) {
      const fresh = newSession(id, data, at, e.sessionRevision ?? 0);
      // An event for a session whose opening this client did not read (the
      // log was rotated). Keep it, with what this event says, and read it:
      // operations from before this event are not in its rows, so its
      // approval and outcome flags come from reads, as for the list's.
      if (e.type !== 'session.opening') {
        fresh.view.state = 'open';
        fresh.fromRead = true;
        d = new Draft(fresh);
        d.needsRead = true;
      } else {
        d = new Draft(fresh);
      }
      drafts.set(id, d);
    } else if (!d) {
      d = new Draft(prev);
      drafts.set(id, d);
    }
    if (e.sessionRevision !== undefined) d.s.view.session_revision = e.sessionRevision;
    d.s.lastAt = Math.max(d.s.lastAt, at);
    d.s.lastCursor = e.cursor;
    if (e.type === 'session.opening') {
      if (prev) relaunch(d, e, data, at);
    } else {
      applyToSession(d, e, data, at, command);
    }
  }
  if (drafts.size === 0) return { ...state, cursor };
  const sessions = { ...state.sessions };
  for (const [id, d] of drafts) {
    sessions[id] = d.s;
    if (d.needsRead) reads?.add(id);
  }
  return { sessions, cursor };
}

/** The state after `e`. */
export function applyEvent(state: Chats, e: KernelEvent): Chats {
  return applyEvents(state, [e]);
}

/** A chat's name: the first line of its first input, or its number (section 4.4). */
export function chatName(s: ChatSession): string {
  // The gateway's name is the one naming function; a session it has not
  // named yet (opened since the list was read) falls back the same way.
  return s.name ?? s.firstLine ?? `Chat ${s.view.session}`;
}

/** One session as the gateway's `/api/sessions` reads give it: the kernel's `session_view`, named. */
export interface SessionRead {
  view: SessionView;
  name: string;
  nameSource: string;
  lastInputAt?: number;
  lastActivityAt?: number;
  /** Only on a service's background run. */
  run?: { service: string };
}

const SESSION_STATES_READ = new Set<string>([
  'opening',
  'open',
  'stopping',
  'quiesced',
  'unavailable',
  'closed',
  'abandoned',
]);
const TURN_STATES = new Set<string>(['waiting', 'running', 'cancelling', 'ended']);

/** Reads one `session_view` with its name, or null if it is not one. Never throws. */
export function parseSessionRead(v: unknown): SessionRead | null {
  if (typeof v !== 'object' || v === null) return null;
  const o = v as Data;
  const session = str(o.session);
  const state = str(o.state);
  const mode = str(o.mode);
  const name = str(o.name);
  const nameSource = str(o.name_source);
  if (
    !session ||
    !state ||
    !SESSION_STATES_READ.has(state) ||
    !mode ||
    !MODES.has(mode) ||
    !name ||
    !nameSource ||
    typeof o.session_revision !== 'number' ||
    typeof o.policy_revision !== 'number' ||
    typeof o.instance !== 'number' ||
    typeof o.steer_pending !== 'boolean' ||
    typeof o.awaiting_approval !== 'boolean' ||
    typeof o.outcome_unknown !== 'boolean'
  ) {
    return null;
  }
  let turn: SessionView['turn'];
  if (o.turn !== undefined) {
    const t = o.turn as Data;
    if (typeof t !== 'object' || t === null || !str(t.turn) || !TURN_STATES.has(str(t.state) ?? '')) {
      return null;
    }
    turn = { turn: str(t.turn)!, state: str(t.state) as TurnState };
  }
  const reason = str(o.unavailable_reason);
  const service = str((o.run as Data | undefined | null)?.service);
  return {
    view: {
      session,
      state: state as SessionState,
      ...(reason ? { unavailable_reason: reason } : {}),
      session_revision: o.session_revision,
      instance: o.instance,
      ...(turn ? { turn } : {}),
      steer_pending: o.steer_pending,
      mode: mode as Mode,
      policy_revision: o.policy_revision,
      awaiting_approval: o.awaiting_approval,
      outcome_unknown: o.outcome_unknown,
      ...(typeof o.budget === 'number' ? { budget: o.budget } : {}),
      ...(typeof o.spent === 'number' ? { spent: o.spent } : {}),
    },
    name,
    nameSource,
    ...(typeof o.last_input_at === 'number' ? { lastInputAt: o.last_input_at } : {}),
    ...(typeof o.last_activity_at === 'number' ? { lastActivityAt: o.last_activity_at } : {}),
    ...(service ? { run: { service } } : {}),
  };
}

/** A cursor's position, `c1.<seq>.<index>`, or null for one this client cannot read. */
function position(c: string): [bigint, bigint] | null {
  const m = /^c1\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/.exec(c);
  return m ? [BigInt(m[1]), BigInt(m[2])] : null;
}

/** Whether `cursor` is after `after`. A cursor this client cannot read is taken as after. */
export function isAfter(cursor: string, after: string): boolean {
  if (after === 'start') return cursor !== 'start';
  if (cursor === 'start') return false;
  const a = position(cursor);
  const b = position(after);
  if (!a || !b) return true;
  return a[0] > b[0] || (a[0] === b[0] && a[1] > b[1]);
}

/**
 * The chats with one session's read applied, as of `cursor`. A read older
 * than an event this client already folded for the session is stale and
 * changes nothing (`stale: true`), so state never goes backwards.
 */
export function applyRead(
  chats: Chats,
  read: SessionRead,
  cursor: string,
): { chats: Chats; stale: boolean } {
  const id = read.view.session;
  const prev = chats.sessions[id];
  if (prev && isAfter(prev.lastCursor, cursor)) return { chats, stale: true };
  const base = prev ?? { ...newSession(id, {}, 0, read.view.session_revision), fromRead: true };
  const next: ChatSession = {
    ...base,
    view: read.view,
    name: read.name,
    nameSource: read.nameSource,
    // These only move forward (the gateway's index, and live events).
    lastOwnerInputAt: Math.max(base.lastOwnerInputAt, read.lastInputAt ?? 0),
    ownerWrote: base.ownerWrote || read.lastInputAt !== undefined,
    lastActivityAt: Math.max(base.lastActivityAt, read.lastActivityAt ?? 0),
    run: read.run,
    lastCursor: cursor,
  };
  return { chats: { ...chats, sessions: { ...chats.sessions, [id]: next } }, stale: false };
}

/** The chats as the gateway's `sessions.list` read them, at `cursor`: the start for following. */
export function chatsFromList(reads: readonly SessionRead[], cursor: string): Chats {
  let chats: Chats = { sessions: {}, cursor };
  for (const r of reads) chats = applyRead(chats, r, cursor).chats;
  return chats;
}

/** The approvals waiting in a session, oldest first. */
export function pendingApprovals(s: ChatSession): Extract<TranscriptItem, { kind: 'op' }>[] {
  // Rows are in log order, so their indices order them.
  return Object.values(s.opRows)
    .sort((a, b) => a - b)
    .map((i) => s.items[i])
    .filter(
      (r): r is Extract<TranscriptItem, { kind: 'op' }> => r?.kind === 'op' && !!r.approval,
    );
}

/** Whether the owner's next message would steer the running turn. */
export function wouldSteer(v: SessionView): boolean {
  return v.state === 'open' && v.turn?.state === 'running' && !v.steer_pending;
}
