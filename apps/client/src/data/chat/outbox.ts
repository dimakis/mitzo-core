// The owner's messages and his stops' holds, as the gateway records them
// (apps/gateway `outbox` and `deliver`; docs/app.md section 4.5, slice 10).
//
// The gateway decides when a message goes, and whether as a turn or a steer;
// the device hands it the text under an ID of its own and shows what the
// gateway says became of it. A device keeps the highest `rev` it has seen of
// each message. Pure functions only: the store owns the state.

import type { Refusal } from '../gateway';

/** What a waiting message waits behind (`Behind` in apps/gateway). */
export type Behind =
  | { reason: 'queued' }
  | { reason: 'earlier_message' }
  | { reason: 'pending_steer' }
  | { reason: 'turn' }
  | { reason: 'kernel'; code: string }
  | { reason: 'gateway'; code: string };

/** How a sent message ended (`Outcome` in apps/gateway). */
export type Outcome =
  | 'turn'
  | 'taken'
  | 'became_turn'
  | 'discarded'
  | 'delivery_unknown'
  | 'not_followed';

/** What became of a message, as far as the gateway knows (`MessageState`). */
export type MessageState =
  | { state: 'waiting'; behind: Behind }
  | { state: 'sending'; lost?: string }
  | { state: 'steered' }
  | { state: 'sent'; outcome: Outcome }
  | { state: 'kept' }
  | { state: 'refused'; code: string }
  | { state: 'taken_back' };

/** One of the owner's messages, as the gateway records it. */
export type OutboxMessage = MessageState & {
  id: string;
  session: string;
  text: string;
  seq: number;
  rev: number;
  /** It goes as a turn: an earlier steer of it was not delivered. */
  as_turn: boolean;
  /** The ID of its latest command (`gw.<id>.<n>`), once one was made. */
  attempt?: string;
  /** Kept back by a stop while its command's answer was unknown: it cannot be taken back. */
  unsettled: boolean;
};

/** A stop command's answer, as the gateway recorded it (`StopAnswer`). */
export type StopAnswer =
  | { answer: 'none' }
  | { answer: 'result'; result: unknown }
  | { answer: 'refused'; refused: unknown }
  | { answer: 'gateway'; code: string };

/** A command as a device made it: the same envelope as `/api/command` takes. */
export interface StopCommandParams {
  id: string;
  owner: string;
  generation: number;
  command: { method: string; session?: string } & Record<string, unknown>;
}

export interface StopCommand {
  params: StopCommandParams;
  answer: StopAnswer;
}

/** A stop's hold on one session (`Hold`). */
export interface Hold {
  session: string;
  /** The stop's request ID. */
  stop: string;
  placedAt: number;
  commands: StopCommand[];
  /** In the gateway's store; `false`: only in its local file, and the stop is incomplete. */
  recorded: boolean;
  /** The services process has not confirmed it, and the stop is incomplete until it does. */
  unconfirmed: boolean;
}

/** A change from the event stream's `outbox` events. */
export type OutboxUpdate =
  | { kind: 'message'; message: OutboxMessage }
  | { kind: 'hold'; session: string; hold: Hold | null };

/**
 * A message this device has written and the gateway has not yet answered
 * for: the device's outbox. It is posted again, with the same ID, when the
 * connection returns, so it is stored once.
 */
export interface PendingMessage {
  id: string;
  session: string;
  text: string;
  /** Its place among this device's pending messages. */
  order: number;
  /** Why the last post did not get an answer, if it did not. */
  refusal?: Refusal;
  /** Whether it is posted again by itself when the connection returns. */
  retries: boolean;
  /**
   * Whether a post of it may have been stored: one whose answer was lost.
   * Until the gateway says otherwise, it is taken back only through the
   * gateway, so that it cannot be both in the composer and sent.
   */
  maybeStored: boolean;
  /** Whether a post of it is out now: its answer decides before a take-back. */
  inFlight?: boolean;
}

export interface Outbox {
  messages: Record<string, OutboxMessage>;
  holds: Record<string, Hold>;
  pending: Record<string, PendingMessage>;
}

export const EMPTY_OUTBOX: Outbox = { messages: {}, holds: {}, pending: {} };

/** The prefix the gateway reserves for its own command IDs. */
export const ATTEMPT_PREFIX = 'gw.';
/** The longest message ID the gateway takes, in bytes (`MESSAGE_ID_MAX`). */
export const MESSAGE_ID_MAX = 100;
const ID = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/;

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

const isString = (v: unknown): v is string => typeof v === 'string';

function parseBehind(v: unknown): Behind | null {
  if (!isObject(v)) return null;
  switch (v.reason) {
    case 'queued':
    case 'earlier_message':
    case 'pending_steer':
    case 'turn':
      return { reason: v.reason };
    case 'kernel':
    case 'gateway':
      return isString(v.code) ? { reason: v.reason, code: v.code } : null;
    default:
      // A reason this version does not know still waits; it is named.
      return isString(v.reason) ? { reason: 'gateway', code: v.reason } : null;
  }
}

function parseState(v: Record<string, unknown>): MessageState | null {
  switch (v.state) {
    case 'waiting': {
      const behind = parseBehind(v.behind);
      return behind ? { state: 'waiting', behind } : null;
    }
    case 'sending':
      if (v.lost !== undefined && !isString(v.lost)) return null;
      return isString(v.lost) ? { state: 'sending', lost: v.lost } : { state: 'sending' };
    case 'steered':
    case 'kept':
    case 'taken_back':
      return { state: v.state };
    case 'sent':
      return isString(v.outcome) ? { state: 'sent', outcome: v.outcome as Outcome } : null;
    case 'refused':
      return isString(v.code) ? { state: 'refused', code: v.code } : null;
    default:
      return null;
  }
}

/** One message from the gateway, or null if it does not fit. */
export function parseMessage(v: unknown): OutboxMessage | null {
  if (
    !isObject(v) ||
    !isString(v.id) ||
    !isString(v.session) ||
    !isString(v.text) ||
    typeof v.seq !== 'number' ||
    typeof v.rev !== 'number'
  ) {
    return null;
  }
  const state = parseState(v);
  if (!state) return null;
  const attempt =
    isObject(v.attempt) && isObject(v.attempt.params) && isString(v.attempt.params.id)
      ? v.attempt.params.id
      : undefined;
  return {
    ...state,
    id: v.id,
    session: v.session,
    text: v.text,
    seq: v.seq,
    rev: v.rev,
    as_turn: v.as_turn === true,
    unsettled: v.unsettled === true,
    ...(attempt ? { attempt } : {}),
  };
}

function parseAnswer(v: unknown): StopAnswer | null {
  if (!isObject(v)) return null;
  switch (v.answer) {
    case 'none':
      return { answer: 'none' };
    case 'result':
      return { answer: 'result', result: v.result };
    case 'refused':
      return { answer: 'refused', refused: v.refused };
    case 'gateway':
      return isString(v.code) ? { answer: 'gateway', code: v.code } : null;
    default:
      return null;
  }
}

/** One hold from the gateway, or null if it does not fit. */
export function parseHold(v: unknown): Hold | null {
  if (
    !isObject(v) ||
    !isString(v.session) ||
    !isString(v.stop) ||
    typeof v.placed_at_ms !== 'number' ||
    !Array.isArray(v.commands)
  ) {
    return null;
  }
  const commands: StopCommand[] = [];
  for (const c of v.commands) {
    if (!isObject(c) || !isObject(c.params) || !isString(c.params.id) || !isObject(c.params.command)) {
      return null;
    }
    const answer = parseAnswer(c);
    if (!answer) return null;
    commands.push({ params: c.params as unknown as StopCommandParams, answer });
  }
  return {
    session: v.session,
    stop: v.stop,
    placedAt: v.placed_at_ms,
    commands,
    recorded: v.recorded === true,
    // Left out once confirmed, and by a gateway that has no services.
    unconfirmed: v.unconfirmed === true,
  };
}

/** `GET /api/messages`: `{messages, holds}`, or null if it does not fit. */
export function parseListing(v: unknown): { messages: OutboxMessage[]; holds: Hold[] } | null {
  if (!isObject(v) || !Array.isArray(v.messages) || !Array.isArray(v.holds)) return null;
  const messages = v.messages.map(parseMessage);
  const holds = v.holds.map(parseHold);
  if (messages.some((m) => m === null) || holds.some((h) => h === null)) return null;
  return { messages: messages as OutboxMessage[], holds: holds as Hold[] };
}

/** One `outbox` event's data, or null if it cannot be read. */
export function parseUpdate(data: string): OutboxUpdate | null {
  let v: unknown;
  try {
    v = JSON.parse(data);
  } catch {
    return null;
  }
  if (!isObject(v)) return null;
  if ('message' in v) {
    const message = parseMessage(v.message);
    return message ? { kind: 'message', message } : null;
  }
  if (isObject(v.hold) && isString(v.hold.session)) {
    if (v.hold.hold === null) return { kind: 'hold', session: v.hold.session, hold: null };
    const hold = parseHold(v.hold.hold);
    return hold && hold.session === v.hold.session
      ? { kind: 'hold', session: hold.session, hold }
      : null;
  }
  return null;
}

/** Keeps the newer of two copies of a message: the highest `rev`. */
export function newer(have: OutboxMessage | undefined, next: OutboxMessage): OutboxMessage {
  return have && have.rev >= next.rev ? have : next;
}

/**
 * The message a command ID was made for: `gw.<id>.<n>` names message `id`.
 * Undefined for a command the device made itself.
 */
export function messageOfCommand(command: string | undefined): string | undefined {
  if (!command?.startsWith(ATTEMPT_PREFIX)) return undefined;
  const rest = command.slice(ATTEMPT_PREFIX.length);
  const dot = rest.lastIndexOf('.');
  return dot > 0 && /^\d+$/.test(rest.slice(dot + 1)) ? rest.slice(0, dot) : undefined;
}

/** FNV-1a, 32 bits, in hexadecimal: a short stable name for a long ID. */
function fnv(s: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h.toString(16).padStart(8, '0');
}

/**
 * The message ID for sending a steer's text again. The same for every tap
 * and every device, so the gateway stores it once: a second "Send again"
 * returns the message already made, and nothing is sent twice.
 */
export function sendAgainId(session: string, steer: string): string {
  const id = `again.${session}.${steer}`;
  if (id.length <= MESSAGE_ID_MAX && ID.test(id)) return id;
  return `again.${session}.${fnv(steer)}.${fnv(`${steer}.${session}`)}`;
}

/**
 * The message ID of an "Ask again" for one expired operation: an owner's
 * writing like any other, so it goes through the outbox — stored once,
 * lifting a stop's hold, in its turn behind waiting messages — and a second
 * tap, here or on another device, finds it already there.
 */
export function askAgainId(session: string, op: string): string {
  const id = `ask.${session}.${op}`;
  if (id.length <= MESSAGE_ID_MAX && ID.test(id)) return id;
  return `ask.${session}.${fnv(op)}.${fnv(`${op}.${session}`)}`;
}

/**
 * The IDs a steer's text is sent again under, in order. The first is the
 * same for every tap and every device, so the gateway stores it once; one
 * taken back spends its ID (the gateway keeps its record), and the next ask
 * goes under the next, until one is unused.
 */
export function* sendAgainIds(session: string, steer: string): Generator<string> {
  const base = sendAgainId(session, steer);
  yield base;
  for (let n = 2; `${base}.${n}`.length <= MESSAGE_ID_MAX; n++) yield `${base}.${n}`;
}

/** Whether the owner can take a message back into the composer: it was certainly never sent. */
export function canTakeBack(m: OutboxMessage): boolean {
  return (m.state === 'waiting' || m.state === 'kept' || m.state === 'refused') && !m.unsettled;
}

/** Whether a message is finished: nothing more happens to it. */
export function finished(m: OutboxMessage): boolean {
  return m.state === 'sent' || m.state === 'taken_back';
}

/**
 * Applies a `GET /api/messages` listing. A message or hold changed by an
 * event since the request was made (`changedSince`) keeps that change: the
 * event is at least as new as the listing, and a later change sends another
 * event. A message not listed and not changed since is finished, and is
 * dropped unless this device already has it finished.
 */
export function applyListing(
  have: Outbox,
  listing: { messages: OutboxMessage[]; holds: Hold[] },
  changedSince: { messages: ReadonlySet<string>; holds: ReadonlySet<string> },
): Outbox {
  const messages: Record<string, OutboxMessage> = {};
  for (const [id, m] of Object.entries(have.messages)) {
    if (finished(m) || changedSince.messages.has(id)) messages[id] = m;
  }
  for (const m of listing.messages) messages[m.id] = newer(messages[m.id], m);
  const holds: Record<string, Hold> = {};
  for (const h of listing.holds) {
    if (!changedSince.holds.has(h.session)) holds[h.session] = h;
  }
  for (const s of changedSince.holds) {
    const h = have.holds[s];
    if (h) holds[s] = h;
  }
  // A message the gateway now has is no longer this device's to post.
  const pending = { ...have.pending };
  for (const id of Object.keys(messages)) delete pending[id];
  return { messages, holds, pending };
}

/** Applies one `outbox` event. */
export function applyUpdate(have: Outbox, u: OutboxUpdate): Outbox {
  if (u.kind === 'message') {
    const id = u.message.id;
    const next = newer(have.messages[id], u.message);
    // A message the gateway has is no longer this device's to post.
    const posted = Object.hasOwn(have.pending, id);
    if (next === have.messages[id] && !posted) return have;
    const { [id]: _posted, ...pending } = have.pending;
    return { ...have, messages: { ...have.messages, [id]: next }, pending };
  }
  const holds = { ...have.holds };
  if (u.hold) holds[u.session] = u.hold;
  else delete holds[u.session];
  return { ...have, holds };
}

/** One of the owner's messages that the transcript does not show yet. */
export type Unsent =
  | { kind: 'message'; message: OutboxMessage }
  | { kind: 'pending'; pending: PendingMessage };

/**
 * The session's messages to show below its transcript, in order: this
 * device's unsent ones, and the gateway's that wait, are kept back or
 * refused, or whose latest command the transcript has no row for yet. One
 * the kernel has a row for is shown by that row — including one already
 * `sent`, which stays here until that row arrives, so it never disappears
 * between the two streams.
 */
export function unsentFor(
  o: Outbox,
  session: string,
  commandRows: Readonly<Record<string, number>> = {},
): Unsent[] {
  const messages = Object.values(o.messages)
    .filter((m) => m.session === session)
    .filter((m) => {
      if (m.state === 'waiting' || m.state === 'kept' || m.state === 'refused') return true;
      if (m.state === 'sending' || m.state === 'steered' || m.state === 'sent') {
        return !(m.attempt && Object.hasOwn(commandRows, m.attempt));
      }
      return false;
    })
    .sort((a, b) => a.seq - b.seq)
    .map((message): Unsent => ({ kind: 'message', message }));
  const pending = Object.values(o.pending)
    .filter((p) => p.session === session)
    .sort((a, b) => a.order - b.order)
    .map((p): Unsent => ({ kind: 'pending', pending: p }));
  return [...messages, ...pending];
}

/** What a stop command's answer was, for its words. */
export type StopOutcome =
  /** Not forwarded yet. */
  | { kind: 'none' }
  /** Admitted, now or before. */
  | { kind: 'admitted' }
  /** The kernel had nothing to change (no running turn, or no instance). */
  | { kind: 'no_effect' }
  | { kind: 'refused'; refusal: Refusal }
  /** The gateway could not forward it or lost its answer: the stop is incomplete. */
  | { kind: 'gateway'; refusal: Refusal };

export function stopOutcome(a: StopAnswer): StopOutcome {
  switch (a.answer) {
    case 'none':
      return { kind: 'none' };
    case 'gateway':
      return { kind: 'gateway', refusal: { source: 'gateway', code: a.code } };
    case 'refused': {
      const r = isObject(a.refused) ? a.refused : {};
      return {
        kind: 'refused',
        refusal: {
          source: 'command',
          code: isString(r.code) ? r.code : '(none)',
          ...(isString(r.detail) ? { detail: r.detail } : {}),
        },
      };
    }
    case 'result': {
      const answer = isObject(a.result) ? a.result.answer : undefined;
      if (answer === 'admitted' || answer === 'duplicate') return { kind: 'admitted' };
      if (answer === 'no_effect') return { kind: 'no_effect' };
      return { kind: 'refused', refusal: { source: 'network', code: 'unexpected_answer' } };
    }
  }
}

/** The method of a stop's command: `turn.cancel` or `session.restart`. */
export const stopMethod = (c: StopCommand): string => c.params.command.method;
