// A room as its log says it is: the fold of its entries. Members, objects,
// verdicts, what waits, the hold and the budget used are all computed here
// (docs/rooms.md section 3.1); nothing about a room is kept anywhere else.

import type {
  DeliveryState,
  Entry,
  EntryOf,
  Publisher,
  RoomObject,
  StatusOf,
  Tap,
  Verdict,
} from './entries';

export interface Member extends Omit<StatusOf<'member_added'>, 'kind' | 'event' | 'cursor'> {
  /** Its place among the members, for its colour. */
  order: number;
  /** Started in this room, for an implementer (section 4.3). */
  started: boolean;
  removed: boolean;
  /** Services have an attempt for it with no answer, so a stop is not confirmed (section 4.6). */
  unconfirmed: boolean;
}

/** One mention of one member, as its latest entry says. */
export interface Delivery {
  message: number;
  to: string;
  state: DeliveryState;
  reason?: string;
  code?: string;
  turn?: string;
}

export interface Pin {
  entry: EntryOf<'pin'>;
  /** The number of the first pin of its line. */
  line: number;
  publishers: Publisher[];
  supersededBy?: number;
  /** Each reviewer's latest verdict on it, by the verdict's number. */
  latest: Map<string, EntryOf<'verdict'>>;
}

export interface Room {
  cursor: string;
  name?: string;
  /** The turn budget the log last gave. */
  budget: number;
  workItem?: string;
  closed: boolean;
  entries: Entry[];
  bySeq: Map<number, Entry>;
  members: Map<string, Member>;
  /** By `deliveryKey`. */
  deliveries: Map<string, Delivery>;
  pins: Map<number, Pin>;
  /** The latest recorded state of each pull request, by `pullRequestKey`. */
  pullRequests: Map<string, StatusOf<'pull_request'>>;
  hold?: StatusOf<'hold'>;
  /** The stop the hold is waiting on, if it is one. */
  openStop?: EntryOf<'stop'>;
  /** The owner's answer to each stop that has one. */
  answers: Map<number, Tap>;
  /** The entry that started the current window (section 4.1). */
  window: number;
  /** Agents' deliveries dispatched in the current window. */
  used: number;
  /** The window each delivery took its slot in, while it holds one. */
  slots: Map<string, number>;
}

/** A room's turn budget until its log gives one. The owner can change it at any time. */
export const DEFAULT_TURN_BUDGET = 12;

export const EMPTY_ROOM: Room = {
  cursor: 'start',
  budget: DEFAULT_TURN_BUDGET,
  closed: false,
  entries: [],
  bySeq: new Map(),
  members: new Map(),
  deliveries: new Map(),
  pins: new Map(),
  pullRequests: new Map(),
  answers: new Map(),
  window: 0,
  used: 0,
  slots: new Map(),
};

export const deliveryKey = (message: number, to: string) => `${message}:${to}`;
export const pullRequestKey = (p: { repository: string; number: number }) =>
  `${p.repository}#${p.number}`;

/** Whether one entry's cursor is after another: they are the entries' numbers. */
export function entryAfter(cursor: string, after: string): boolean {
  return Number(cursor) > (after === 'start' ? -1 : Number(after));
}

/** The names of an object that never change: two pins of it name the same thing. */
function objectKey(o: RoomObject): string {
  switch (o.type) {
    case 'artifact':
      return `artifact ${o.id} ${o.revision}`;
    case 'commit':
      return `commit ${o.repository} ${o.sha}`;
    case 'pr':
      return `pr ${pullRequestKey(o)} ${o.head}`;
  }
}

/** The room after `entries`, which are in order and after its cursor. */
export function applyEntries(prev: Room, entries: readonly Entry[]): Room {
  const r: Room = {
    ...prev,
    entries: [...prev.entries, ...entries],
    bySeq: new Map(prev.bySeq),
    members: new Map(prev.members),
    deliveries: new Map(prev.deliveries),
    pins: new Map(prev.pins),
    pullRequests: new Map(prev.pullRequests),
    answers: new Map(prev.answers),
    slots: new Map(prev.slots),
  };
  for (const e of entries) {
    r.cursor = e.cursor;
    r.bySeq.set(e.seq, e);
    applyEntry(r, e);
  }
  return r;
}

/** An entry that names something the log does not have: reported, and the rest of the room still draws. */
function dangling(e: Entry, what: string) {
  console.warn('[mitzo] room entry names something not in the log', {
    stage: 'room_fold',
    code: 'dangling_reference',
    entry: e.seq,
    what,
  });
}

function startWindow(r: Room, e: Entry) {
  r.window = e.seq;
  r.used = 0;
}

function applyEntry(r: Room, e: Entry) {
  switch (e.kind) {
    case 'message':
      // The owner's post starts a window only when it mentions someone.
      if (e.author === 'owner' && e.mentions.length > 0) startWindow(r, e);
      return;
    case 'delivery':
      return applyDelivery(r, e);
    case 'pin': {
      const old = e.supersedes === undefined ? undefined : r.pins.get(e.supersedes);
      if (e.supersedes !== undefined && !old) dangling(e, 'pin');
      if (old) r.pins.set(old.entry.seq, { ...old, supersededBy: e.seq });
      r.pins.set(e.seq, {
        entry: e,
        line: old?.line ?? e.seq,
        publishers: e.publishers,
        latest: new Map(),
      });
      return;
    }
    case 'verdict': {
      const pin = r.pins.get(e.pin);
      if (!pin) return dangling(e, 'pin');
      r.pins.set(e.pin, { ...pin, latest: new Map(pin.latest).set(e.author, e) });
      return;
    }
    case 'stop':
      r.openStop = e;
      return;
    case 'status':
      return applyStatus(r, e);
    case 'unknown':
      return;
  }
}

/**
 * The budget counts agents' deliveries dispatched in the current window. A
 * slot is given back only by a refusal or a withdrawal, once, and only in the
 * window it was taken in: a release that arrives after the owner has acted
 * changes nothing in the new window (section 4.1).
 */
function applyDelivery(r: Room, e: EntryOf<'delivery'>) {
  const key = deliveryKey(e.message, e.to);
  const { message, to, state, reason, code, turn } = e;
  r.deliveries.set(key, { message, to, state, reason, code, turn });
  const post = r.bySeq.get(message);
  if (!post) dangling(e, 'message');
  if (post?.author === 'owner') return;
  if (state === 'dispatched') {
    r.slots.set(key, r.window);
    r.used += 1;
  } else if (state === 'refused' || state === 'withdrawn') {
    if (r.slots.get(key) === r.window) r.used -= 1;
    r.slots.delete(key);
  }
}

function applyStatus(r: Room, e: EntryOf<'status'>) {
  const change = (handle: string, to: Partial<Member>) => {
    const m = r.members.get(handle);
    if (m) r.members.set(handle, { ...m, ...to });
    else dangling(e, 'member');
  };
  switch (e.event) {
    case 'opened':
      r.name = e.name;
      r.budget = e.budget;
      r.workItem = e.work_item;
      return;
    case 'closed':
      r.closed = true;
      return;
    case 'budget':
      r.budget = e.budget;
      return;
    case 'member_added': {
      const { kind: _kind, event: _event, cursor: _cursor, ...added } = e;
      r.members.set(e.handle, {
        ...added,
        order: r.members.size,
        started: false,
        removed: false,
        unconfirmed: false,
      });
      return;
    }
    case 'member_removed':
      return change(e.handle, { removed: true });
    case 'member_started':
      return change(e.handle, { started: e.started });
    case 'member_stop':
      return change(e.handle, { unconfirmed: e.state === 'unconfirmed' });
    case 'hold':
      r.hold = e;
      return;
    case 'hold_ended':
      if (r.openStop) r.answers.set(r.openStop.seq, e.tap);
      r.hold = undefined;
      r.openStop = undefined;
      // Not yet and Drop start no window (section 4.5).
      if (e.tap === 'continue' || e.tap === 'go') startWindow(r, e);
      return;
    case 'publisher_added':
      for (const [seq, pin] of r.pins) {
        if (objectKey(pin.entry.object) !== objectKey(e.object)) continue;
        const { who, family } = e;
        r.pins.set(seq, { ...pin, publishers: [...pin.publishers, { who, family }] });
      }
      return;
    case 'pull_request':
      r.pullRequests.set(pullRequestKey(e), e);
      return;
    case 'turn_ended':
      return;
  }
}

/** The taps a hold offers (section 4.5): only Go releases what a stop holds, so Continue is not offered there. */
export function tapsFor(hold: StatusOf<'hold'>): Tap[] {
  return hold.reason === 'start_implementing' ? ['go', 'not_yet', 'drop'] : ['continue', 'drop'];
}

const WAITS: ReadonlySet<DeliveryState> = new Set(['waiting', 'refused', 'withdrawn']);

/**
 * The agents' deliveries that wait: what a hold keeps back, and what Drop
 * discards. A refused or withdrawn attempt has ended, and its delivery waits
 * for another until it is dropped (section 4.5).
 */
export function waitingDeliveries(r: Room): Delivery[] {
  return [...r.deliveries.values()].filter((d) => WAITS.has(d.state));
}

/**
 * Whether what was said of a pin no longer holds: a newer pin supersedes it,
 * or it is a pull request whose recorded head has moved (sections 3.5, 3.7).
 */
export function isStale(r: Room, pin: Pin): boolean {
  if (pin.supersededBy !== undefined) return true;
  const o = pin.entry.object;
  if (o.type !== 'pr') return false;
  const live = r.pullRequests.get(pullRequestKey(o));
  return live !== undefined && live.head !== o.head;
}

/** Each reviewer's latest verdict decides: one approve, and nothing else said (section 3.5). */
export function isApproved(pin: Pin): boolean {
  const verdicts = latestVerdicts(pin);
  return verdicts.length > 0 && verdicts.every((v) => v === 'approve');
}

const latestVerdicts = (pin: Pin): Verdict[] => [...pin.latest.values()].map((v) => v.verdict);

export type Stage =
  | 'draft'
  | 'in review'
  | 'changes requested'
  | 'approved'
  | 'PR open'
  | 'merged'
  | 'closed';

/** The chip of a line, from its latest pin (section 3.7). Nothing decides anything from it. */
export function stageOf(r: Room, pin: Pin): Stage {
  const o = pin.entry.object;
  if (o.type === 'pr') {
    const live = r.pullRequests.get(pullRequestKey(o));
    if (live && live.state !== 'open') return live.state;
  }
  if (!isStale(r, pin)) {
    if (isApproved(pin)) return 'approved';
    if (latestVerdicts(pin).some((v) => v === 'changes' || v === 'reject')) return 'changes requested';
  }
  if (o.type === 'pr') return 'PR open';
  const asked = r.entries.some(
    (e) => e.kind === 'message' && e.cites === pin.entry.seq && e.mentions.length > 0,
  );
  return asked || pin.latest.size > 0 ? 'in review' : 'draft';
}

/** The latest pin of each line, oldest line first. */
export function currentPins(r: Room): Pin[] {
  return [...r.pins.values()]
    .filter((p) => p.supersededBy === undefined)
    .sort((a, b) => a.line - b.line);
}

/** The members still in the room, in the order they joined. */
export function presentMembers(r: Room): Member[] {
  return [...r.members.values()].filter((m) => !m.removed);
}
