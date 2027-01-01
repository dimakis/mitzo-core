// Words for a room: one function per surface. Every reason in the room's
// closed lists (docs/rooms.md section 4.5) has text here; one this client does
// not know is named, never blank.

import { describeStop, messageSentence, TURN_END_REASONS, UNAVAILABLE_REASONS } from '../chat/describe';
import type { ChatSession } from '../chat/model';
import type { Hold, OutboxMessage } from '../chat/outbox';
import type { NeedsYouItem } from '../gateway';
import { itemSentence } from '../needs-you/describe';
import { describeRefusal } from '../refusals';
import type { EntryOf, RoomObject, StatusOf, Tap, Verdict } from './entries';
import { type Delivery, type Member, type Pin, type Room, waitingDeliveries } from './room';

type Table = Record<string, string>;

const pick = (table: Table, v: string | undefined, what: string): string =>
  v !== undefined && Object.hasOwn(table, v)
    ? table[v]
    : `${what} this version of Mitzo does not know (${v ?? 'none'})`;

const kernelReason = (code: string) => describeRefusal({ source: 'command', code }).text;

/** Why the whole room is held. */
export const HOLD_REASONS: Table = {
  turn_budget: 'Turn budget used',
  no_progress: 'Two members went back and forth without a pin or a verdict',
  start_implementing: 'Waiting for you to start an implementer',
  interrupted: 'The kernel restarted',
  stopped: 'Stopped by you',
  kernel_refused: 'The kernel could not take a message',
};

export function holdText(r: Room, hold: StatusOf<'hold'>): string {
  const why = pick(HOLD_REASONS, hold.reason, 'Held, for a reason');
  const count = hold.reason === 'turn_budget' ? ` · ${r.used} of ${r.budget}` : '';
  const code = hold.code ? `: ${kernelReason(hold.code)}` : '';
  return `${why}${count}${code}`;
}

/** Why one delivery waits, without holding the room. */
export const WAIT_REASONS: Table = {
  recipient_busy: 'they are working',
  held_by_owner: 'you stopped them in their own chat',
  needs_owner: 'something in the room needs you first',
  state_behind: 'their state is still being read',
};

/** Why the room dropped a delivery; a kernel code is in the kernel's words. */
export const DROP_REASONS: Table = {
  cite_required: 'it did not name what to work on',
  weak_mediation: 'this engine’s tool checks are weaker than the room requires',
  not_a_member: 'they are no longer in the room',
  not_yet: 'you said not yet',
  owner_dropped: 'you dropped it',
  stopped: 'you stopped them',
};

/** What became of an agent's mention, on the message that made it. */
export function deliveryText(r: Room, d: Delivery): string {
  switch (d.state) {
    case 'waiting':
    case 'refused':
    case 'withdrawn':
      if (r.hold) return 'Held';
      return d.reason ? `Waiting: ${pick(WAIT_REASONS, d.reason, 'a reason')}` : 'Waiting';
    case 'dispatched':
      return 'Sending';
    case 'unknown':
      return 'Not confirmed: the kernel has not answered';
    case 'delivered':
      return 'Delivered';
    case 'dropped': {
      if (d.code) return `Not delivered. ${kernelReason(d.code)}`;
      return `Not delivered: ${pick(DROP_REASONS, d.reason, 'a reason')}`;
    }
    case 'outcome':
      return 'Delivered';
  }
}

/**
 * What became of the owner's message for one member it mentions: the final
 * outcome once the log has it, and until then the gateway's own record.
 */
export function receiptText(d: Delivery | undefined, sent: OutboxMessage | undefined): string {
  if (d?.state === 'outcome') {
    const base = { id: '', session: '', text: '', seq: 0, rev: 0, as_turn: false, unsettled: false };
    if (d.code) return messageSentence({ ...base, state: 'refused', code: d.code });
    return messageSentence({ ...base, state: 'sent', outcome: d.reason as 'turn' });
  }
  return sent ? messageSentence(sent) : 'Recorded in the room. What became of it is not known yet.';
}

export const TAP_LABELS: Record<Tap, string> = {
  continue: 'Continue',
  go: 'Go',
  not_yet: 'Not yet',
  drop: 'Drop',
};

export const VERDICT_LABELS: Record<Verdict, string> = {
  approve: 'approved',
  changes: 'asked for changes',
  reject: 'rejected',
  incomplete: 'could not finish the review',
};

export const shortHash = (h: string) => h.slice(0, 7);

/** An object in a few words: "Plan r2", "Fix the parser · 1a2b3c4", "PR 31". */
export function pinLabel(pin: { object: RoomObject; title: string }): string {
  const o = pin.object;
  switch (o.type) {
    case 'artifact':
      return `${pin.title} r${o.revision}`;
    case 'commit':
      return `${pin.title} · ${shortHash(o.sha)}`;
    case 'pr':
      return `PR ${o.number}`;
  }
}

/** The exact thing an object is, which no later version changes. */
export function objectText(o: RoomObject): string {
  switch (o.type) {
    case 'artifact':
      return `artifact ${o.id} · rev ${o.revision} · sha256 ${shortHash(o.sha256)}`;
    case 'commit':
      return `commit ${o.repository}@${shortHash(o.sha)}`;
    case 'pr':
      return `pull request ${o.repository}#${o.number} · head ${shortHash(o.head)}`;
  }
}

/**
 * Whether a review is independent of who published the object, which version
 * 1 can deny and never confirm (section 3.5).
 */
export function independenceText(v: EntryOf<'verdict'>): string {
  const { answer, reason } = v.independent;
  if (answer === 'unknown') return 'not known';
  return reason === 'reviewer_is_publisher'
    ? 'no, the reviewer published it'
    : reason === 'same_family'
      ? 'no, same model family as a publisher'
      : `no, ${reason ?? 'no reason given'}`;
}

/** Who published an object, each with its model family. */
export function publisherNames(pin: Pin): string {
  if (pin.publishers.length === 0) return 'not recorded';
  return pin.publishers
    .map((p) => {
      const who = p.who === 'owner' ? 'you' : `@${p.who}`;
      return p.family ? `${who} (${p.family})` : who;
    })
    .join(', ');
}

export const publishersText = (pin: Pin): string => `Published by ${publisherNames(pin)}`;

export const pullRequestState = (p: StatusOf<'pull_request'>): string =>
  p.state === 'open' ? (p.gate ?? 'open') : p.state;

export const pullRequestText = (p: StatusOf<'pull_request'>): string => `PR ${p.number} · ${pullRequestState(p)}`;

/** Why a turn that a delivery started is listed: it did not complete, or it never posted. */
export function turnEndedText(e: StatusOf<'turn_ended'>): string {
  return e.how === 'no_post'
    ? `@${e.handle} finished without posting`
    : `@${e.handle}: ${pick(TURN_END_REASONS, e.how, 'the turn ended for a reason')}`;
}

/** One line for a status entry, or null for one shown another way. */
export function statusText(e: EntryOf<'status'>): string | null {
  switch (e.event) {
    case 'opened':
      return 'Room opened';
    case 'closed':
      return 'Room closed';
    case 'budget':
      return `Turn budget set to ${e.budget}`;
    case 'member_added':
      return `@${e.handle} joined${e.sees === 'everything' ? ' and can read the conversation so far' : ''}`;
    case 'member_removed':
      return `@${e.handle} was removed`;
    case 'member_started':
      return e.started ? `@${e.handle} was started` : `@${e.handle} counts as not started again`;
    case 'hold_ended':
      return {
        continue: 'You continued the room',
        go: 'You said go',
        not_yet: 'You said not yet',
        drop: 'You dropped what was waiting',
      }[e.tap];
    case 'hold':
      return `Room held · ${pick(HOLD_REASONS, e.reason, 'Held, for a reason')}`;
    case 'turn_ended':
      return turnEndedText(e);
    case 'pull_request':
      return pullRequestText(e);
    // On the member's chip, and on the pin.
    case 'member_stop':
    case 'publisher_added':
      return null;
  }
}

/** What a status entry means for the room, where its line does not say it. */
export function statusDetail(e: EntryOf<'status'>, r: Room): string | null {
  if (e.event === 'hold') {
    return e.reason === 'stopped'
      ? 'The room is held until you continue. Nothing is retried.'
      : 'Continue starts a new window of agent turns. Drop discards what waits.';
  }
  if (e.event !== 'hold_ended') return null;
  return e.tap === 'go' || e.tap === 'continue'
    ? `A new window of ${r.budget} agent turns. What waits is sent in order.`
    : 'No new window starts, and the turns used stay used.';
}

export type MemberState =
  | 'opening'
  | 'idle'
  | 'not_started'
  | 'working'
  | 'needs_you'
  | 'recovery_hold'
  | 'blocked'
  | 'stopping'
  | 'stop_unconfirmed'
  | 'stopped'
  | 'unavailable'
  | 'stop_incomplete'
  | 'closed'
  | 'unread';

export interface MemberStatus {
  state: MemberState;
  /** The state in a word or two, for the chip. */
  label: string;
  /** Why, or what comes next, when there is more to say. */
  detail?: string;
}

const STOP_LABELS = {
  stopping: 'Stopping',
  stop_unconfirmed: 'Quiesced, stop unconfirmed',
  stopped: 'Stopped',
  stop_incomplete: 'Stop incomplete',
} as const;

const stopStatus = (state: keyof typeof STOP_LABELS, detail?: string): MemberStatus => ({
  state,
  label: STOP_LABELS[state],
  detail,
});

const BLOCKING_KINDS = new Set(['cannot_take_turn', 'model_access']);
const OWNER_KINDS = new Set(['approval_waiting', 'outcome_unknown']);

/**
 * What a member is doing, from the kernel's state of its session, the
 * gateway's record of a stop, and the one fact only services have: an
 * attempt that was never answered (section 4.6).
 */
export function memberStatus(
  member: Member,
  chat: ChatSession | undefined,
  /** The gateway's stop record for the session, if one stands. */
  stop: Hold | undefined,
  /** What of the "Needs you" list is about this session. */
  needs: readonly NeedsYouItem[],
): MemberStatus {
  if (!chat) return { state: 'unread', label: 'State not read yet' };
  const v = chat.view;
  if (v.state === 'unavailable') {
    return {
      state: 'unavailable',
      label: 'Unavailable',
      detail: `It could not be shown stopped: ${pick(UNAVAILABLE_REASONS, v.unavailable_reason, 'a reason')}.`,
    };
  }
  if (v.state === 'closed' || v.state === 'abandoned') return { state: 'closed', label: 'Closed' };
  // The stop is not on record yet, so nothing keeps the room's messages back.
  if (stop && !stop.recorded) {
    return stopStatus('stop_incomplete', 'The stop is not recorded yet.');
  }
  // Services may have sent a message before they had the hold, and it could
  // still start the member, quiesced or not.
  if (stop?.unconfirmed) {
    return stopStatus('stop_incomplete', 'Services have not confirmed the hold yet.');
  }
  if (v.state === 'quiesced') {
    return member.unconfirmed
      ? stopStatus('stop_unconfirmed', 'A message sent before the stop has no answer and could still start it.')
      : stopStatus('stopped');
  }
  const restart = stop?.commands.find((c) => c.params.command.method === 'session.restart');
  if (stop && restart) {
    const report = describeStop(stop, chat);
    if (report.canComplete || report.refused) {
      return stopStatus('stop_incomplete', report.lines.find((l) => l.startsWith('Stop incomplete')));
    }
    const { instance } = restart.params.command;
    if (typeof instance === 'number' && v.instance > instance) {
      return stopStatus('stop_incomplete', 'It started again after the stop.');
    }
    return stopStatus('stopping');
  }
  if (v.state === 'stopping' || v.turn?.state === 'cancelling') return stopStatus('stopping');
  const about = (kinds: ReadonlySet<string>) => {
    const item = needs.find((i) => kinds.has(i.kind));
    return item && itemSentence(item);
  };
  if (v.awaiting_approval || v.outcome_unknown) {
    return { state: 'needs_you', label: 'Needs you', detail: about(OWNER_KINDS) };
  }
  const blocked = about(BLOCKING_KINDS);
  if (blocked) return { state: 'blocked', label: 'Blocked', detail: blocked };
  const recovery = about(new Set(['recovery_hold']));
  if (v.turn && v.turn.state !== 'ended') return { state: 'working', label: 'Working', detail: recovery };
  if (recovery) return { state: 'recovery_hold', label: 'Recovery hold', detail: recovery };
  if (stop) {
    return { state: 'blocked', label: 'Blocked', detail: 'You stopped it in its own chat, which holds its messages.' };
  }
  if (v.state === 'opening') return { state: 'opening', label: 'Starting' };
  if (isImplementer(chat) && !member.started) return { state: 'not_started', label: 'Not started' };
  return { state: 'idle', label: 'Idle' };
}

/** A member that can make changes without asking first (section 4.3). */
export const isImplementer = (chat: ChatSession | undefined) =>
  chat !== undefined && chat.view.mode !== 'ask';

/** The budget line: "2 of 12 agent turns". */
export const budgetLine = (r: Room): string => `${r.used} of ${r.budget} agent turns`;

/** The composer's line: what needs the owner first, else who works and what of the budget is used. */
export function roomLine(
  r: Room,
  members: readonly { handle: string; status: MemberStatus }[],
): { text: string; warning: boolean } {
  const inState = (...states: MemberState[]) => members.filter((m) => states.includes(m.status.state));
  const names = (list: readonly { handle: string }[]) => list.map((m) => `@${m.handle}`).join(', ');
  const unconfirmed = inState('stop_unconfirmed', 'stop_incomplete');
  if (unconfirmed.length) return { text: `${names(unconfirmed)} · Stop unconfirmed`, warning: true };
  if (r.hold?.reason === 'start_implementing') return { text: 'Held · answer the stop', warning: true };
  if (r.hold) return { text: holdText(r, r.hold), warning: true };
  const waiting = inState('needs_you');
  if (waiting.length) return { text: `${names(waiting)} needs you`, warning: true };
  const working = inState('working');
  const doing = working.length
    ? `${names(working)} working · `
    : inState('idle', 'not_started').length === members.length
      ? 'All idle · '
      : '';
  return { text: doing + budgetLine(r), warning: false };
}

/** What Drop is about to discard, for its confirmation. */
export function dropText(r: Room): string {
  const n = waitingDeliveries(r).length;
  return n === 1 ? 'Drop the 1 waiting message?' : `Drop all ${n} waiting messages?`;
}
