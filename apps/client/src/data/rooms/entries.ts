// A room's log entries as the gateway's stream gives them (docs/rooms.md
// section 5.6). Each kind is written once, as the check its fields must pass,
// and its type comes from that check. An entry this client does not know, or
// cannot read, keeps its place in the log and is named; it is never dropped.

type Check<T> = (v: unknown) => v is T;
type Checked<C> = C extends Check<infer T> ? T : never;
type Fields = Record<string, Check<unknown>>;
type OptionalKeys<F extends Fields> = {
  [K in keyof F]: undefined extends Checked<F[K]> ? K : never;
}[keyof F];
type Shape<F extends Fields> = { [K in Exclude<keyof F, OptionalKeys<F>>]: Checked<F[K]> } & {
  [K in OptionalKeys<F>]?: Checked<F[K]>;
};

type Raw = Record<string, unknown>;
const isRaw = (v: unknown): v is Raw => typeof v === 'object' && v !== null && !Array.isArray(v);
const str = (v: unknown): v is string => typeof v === 'string';
const num = (v: unknown): v is number => typeof v === 'number' && Number.isSafeInteger(v) && v >= 0;
const bool = (v: unknown): v is boolean => typeof v === 'boolean';
const opt =
  <T>(c: Check<T>) =>
  (v: unknown): v is T | undefined =>
    v === undefined || c(v);
const list =
  <T>(c: Check<T>) =>
  (v: unknown): v is T[] =>
    Array.isArray(v) && v.every(c);
const oneOf =
  <const T extends readonly unknown[]>(...values: T) =>
  (v: unknown): v is T[number] =>
    values.includes(v);
const shape =
  <F extends Fields>(fields: F) =>
  (v: unknown): v is Shape<F> =>
    isRaw(v) && Object.entries(fields).every(([k, c]) => c(v[k]));

const artifact = shape({ type: oneOf('artifact'), id: str, revision: str, sha256: str });
const commit = shape({ type: oneOf('commit'), repository: str, sha: str });
const pr = shape({ type: oneOf('pr'), repository: str, number: num, head: str });
export type RoomObject = Checked<typeof artifact> | Checked<typeof commit> | Checked<typeof pr>;
const object = (v: unknown): v is RoomObject => artifact(v) || commit(v) || pr(v);

/** A member, or the owner, that the application recorded publishing an object. */
const publisher = { who: str, family: opt(str) };
export type Publisher = Shape<typeof publisher>;

const tap = oneOf('continue', 'go', 'not_yet', 'drop');
export type Tap = Checked<typeof tap>;
const verdict = oneOf('approve', 'changes', 'reject', 'incomplete');
export type Verdict = Checked<typeof verdict>;
/** What becomes of an agent's delivery. An owner's has one entry, with `outcome`. */
const deliveryState = oneOf(
  'waiting',
  'dispatched',
  'unknown',
  'delivered',
  'refused',
  'withdrawn',
  'dropped',
  'outcome',
);
export type DeliveryState = Checked<typeof deliveryState>;

const KINDS = {
  message: shape({ text: str, mentions: list(str), cites: opt(num), link: opt(num), post: opt(str) }),
  delivery: shape({
    message: num,
    to: str,
    state: deliveryState,
    reason: opt(str),
    code: opt(str),
    turn: opt(str),
  }),
  pin: shape({ object, title: str, supersedes: opt(num), publishers: list(shape(publisher)) }),
  verdict: shape({
    pin: num,
    verdict,
    note: opt(str),
    review: opt(num),
    family: opt(str),
    // Never `yes` in version 1.
    independent: shape({ answer: oneOf('no', 'unknown'), reason: opt(str) }),
  }),
  stop: shape({ member: str, delivery: num, pin: num }),
};

const EVENTS = {
  opened: shape({ name: str, budget: num, work_item: opt(str) }),
  closed: shape({}),
  budget: shape({ budget: num }),
  // The engine, model and family it joined with, and its mediation level when
  // that is weaker than complete.
  member_added: shape({
    handle: str,
    session: str,
    profile: opt(str),
    profile_revision: opt(str),
    engine: str,
    model: str,
    family: str,
    mediation: opt(str),
    sees: oneOf('from_joining', 'everything'),
  }),
  member_removed: shape({ handle: str }),
  member_started: shape({ handle: str, started: bool }),
  member_stop: shape({ handle: str, state: oneOf('unconfirmed', 'confirmed') }),
  hold: shape({ reason: str, code: opt(str) }),
  hold_ended: shape({ tap }),
  turn_ended: shape({ handle: str, turn: str, how: str }),
  publisher_added: shape({ object, ...publisher }),
  pull_request: shape({
    repository: str,
    number: num,
    head: str,
    state: oneOf('open', 'merged', 'closed'),
    gate: opt(str),
  }),
};

// `author` is `owner`, `room`, or a member's handle; `cause` is the entry that
// caused this one.
const common = {
  seq: num,
  at: num,
  author: str,
  cause: opt(num),
  session: opt(str),
  op: opt(str),
};

type Status = {
  [E in keyof typeof EVENTS]: { kind: 'status'; event: E } & Checked<(typeof EVENTS)[E]>;
}[keyof typeof EVENTS];
type Body =
  | { [K in keyof typeof KINDS]: { kind: K } & Checked<(typeof KINDS)[K]> }[keyof typeof KINDS]
  | Status
  | { kind: 'unknown'; what: string };

/** `cursor` is the entry's number as text: the stream's event ID, and the room's cursor. */
export type Entry = Body & Shape<typeof common> & { cursor: string };
/** The entries of one kind, and the status entries of one event. */
export type EntryOf<K extends Entry['kind']> = Extract<Entry, { kind: K }>;
export type StatusOf<E extends keyof typeof EVENTS> = Extract<Entry, { event: E }>;

/** What an entry is, for one that cannot be shown as itself, or null when it reads. */
function problem(raw: Raw): string | null {
  const status = raw.kind === 'status';
  const table: Record<string, Check<unknown>> = status ? EVENTS : KINDS;
  const name = String(status ? raw.event : raw.kind);
  const what = status ? `status ${name}` : name;
  if (!Object.hasOwn(table, name)) return what;
  return shape(common)(raw) && table[name](raw) ? null : `${what} (unreadable)`;
}

/** Reads one `entry` server-sent event, whose ID is the entry's number. Never throws. */
export function parseEntry(id: string, data: string): Entry {
  let raw: Raw = {};
  let what: string | null = '(unreadable)';
  try {
    const read: unknown = JSON.parse(data);
    if (isRaw(read)) {
      raw = read;
      what = problem(read);
    }
  } catch {
    // Not JSON: named and reported below, like any entry that cannot be read.
  }
  if (what === null) return { ...raw, cursor: String(raw.seq) } as unknown as Entry;
  console.warn('[mitzo] unknown room entry', { stage: 'room_stream', code: 'unknown_entry', cursor: id, what });
  return {
    kind: 'unknown',
    what,
    cursor: id,
    seq: Number(id) || 0,
    at: num(raw.at) ? raw.at : 0,
    author: str(raw.author) ? raw.author : 'room',
  };
}
