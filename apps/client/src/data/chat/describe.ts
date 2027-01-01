// Words for what the kernel records about a chat: one function per surface
// (docs/app.md sections 4.4 and 4.5). Every reason in the kernel's closed
// lists that a chat shows has text here; `describe.test.ts` checks them
// against schemas/client/v1. An unknown value is named, never blank.

import { describeRefusal } from '../refusals';
import type { ChatSession, OpStatus, SessionView, SteerStatus, TranscriptItem } from './model';
import {
  stopMethod,
  stopOutcome,
  type Hold,
  type OutboxMessage,
  type PendingMessage,
  type StopCommand,
} from './outbox';
import type { StreamState } from './store';

/** The stream's state in words, when it is not simply live. */
export function streamText(s: StreamState): string | null {
  if (s.state === 'live' || s.state === 'idle') return null;
  if (s.state === 'reopening') {
    return `Reconnecting: opening the event stream again in ${Math.ceil(s.inMs / 1000)} s.`;
  }
  const { text, next } = describeRefusal(s.refusal);
  return `The event stream stopped: ${text} ${next}`;
}

type Table = Record<string, string>;

const pick = (table: Table, v: string | undefined, what: string): string =>
  v !== undefined && Object.hasOwn(table, v)
    ? table[v]
    : `${what} this version of Mitzo does not know (${v ?? 'none'})`;

/** `common.schema.json` `stop_cause`: why a session is stopping. */
export const STOP_CAUSES: Table = {
  launch_failed: 'the agent could not be started',
  launch_deadline: 'the agent took too long to start',
  close: 'the chat is being closed',
  restart: 'the agent is being restarted',
  revoked: 'its grant was revoked',
  grant_expired: 'its grant expired',
  cancel_deadline: 'a turn did not stop in time',
  steer_unresolved: 'a steer could not be settled',
  interrupt_cannot_stop: 'this agent cannot stop a running tool without a restart',
  protocol_violation: 'the agent broke its protocol',
  harness_lost: 'the agent’s process was lost',
  relay_failed: 'the model relay failed',
  retry: 'containment is being retried',
  credential_unavailable: 'no model credential could be issued',
};

/** `common.schema.json` `unavailable_reason`. */
export const UNAVAILABLE_REASONS: Table = {
  not_quiesced: 'its processes could not be shown stopped',
  membership_unknown: 'the kernel cannot tell which processes are its own',
  self_test: 'the kernel’s self-test has not passed',
  relay: 'the model relay is not available',
};

/** `common.schema.json` `turn_end_reason`. */
export const TURN_END_REASONS: Table = {
  completed: 'Done',
  cancelled: 'Stopped',
  failed: 'The turn failed',
  limit: 'The turn reached a limit',
  kernel_restart: 'The turn ended when the kernel restarted',
};

/** `common.schema.json` `deny_reason`. */
export const DENY_REASONS: Table = {
  policy: 'not allowed by this chat’s mode',
  approver: 'rejected',
  expired: 'expired, not answered',
  stale_authority: 'the chat’s permissions changed first',
  provider_unavailable: 'the tool’s provider was unavailable',
  kernel_restart: 'the kernel restarted first',
  credential_expired: 'the chat’s access to GitHub had expired',
};

/** `common.schema.json` `discard_cause`. */
export const DISCARD_CAUSES: Table = {
  left_over: 'Not read: it was left over when the turn ended.',
  stopped: 'Not read: the agent was restarted.',
  kernel_restart: 'Not read: the kernel restarted.',
  refused: 'Not read: the agent refused it.',
};

/** `common.schema.json` `unknown_reason`. */
export const UNKNOWN_REASONS: Table = {
  timeout: 'the tool did not answer in time',
  provider_protocol: 'the tool’s provider broke its protocol',
  no_result: 'the agent reported no result',
  harness_lost: 'the agent’s process was lost',
  revoked: 'the chat’s grant was revoked',
  protocol_violation: 'the agent broke its protocol',
  session_stopped: 'the chat stopped first',
  kernel_restart: 'the kernel restarted',
  relay_no_answer: 'GitHub’s answer did not arrive',
};

/** What became of a steer (docs/app.md section 4.5, the table of steer outcomes). */
export function steerSentence(status: SteerStatus, cause?: string): string {
  switch (status) {
    case 'accepted':
      return 'Sending';
    case 'written':
      return 'Sent. The agent takes it at its next step.';
    case 'taken':
      return 'Read during this turn';
    case 'became_turn':
      return 'Read. It is now the next turn.';
    case 'not_delivered':
      return 'Not sent: the turn ended first. It goes as the next turn.';
    case 'discarded':
      return pick(DISCARD_CAUSES, cause, 'Not read, for a reason');
    case 'delivery_unknown':
      return 'The kernel restarted while sending.';
  }
}

/**
 * Whether a steer's outcome leaves the owner to decide whether to send it
 * again. One not delivered is certain, and the gateway sends it as the next
 * turn by itself; one discarded, or whose delivery is unknown, only the owner
 * sends again (docs/app.md section 4.5).
 */
export function steerNeedsOwner(status: SteerStatus): boolean {
  return status === 'discarded' || status === 'delivery_unknown';
}

/** "less than a minute", "12 min", "2 h 5 min". */
export function durationText(ms: number): string {
  const m = Math.floor(Math.max(0, ms) / 60_000);
  if (m < 1) return 'less than a minute';
  if (m < 60) return `${m} min`;
  const h = Math.floor(m / 60);
  return m % 60 ? `${h} h ${m % 60} min` : `${h} h`;
}

/** The operation in flight in a chat, if one is: its tool and since when. */
export function opInFlight(s: ChatSession): { tool: string; since: number } | undefined {
  for (let i = s.items.length - 1; i >= 0; i--) {
    const row = s.items[i];
    if (row.kind === 'op' && (row.status === 'dispatching' || row.status === 'awaiting_approval')) {
      return { tool: row.tool, since: row.at };
    }
    if (row.kind === 'turn_end') return undefined;
  }
  return undefined;
}

/**
 * What a waiting message waits on in the chat: the operation in flight, since
 * when, and when the kernel last heard from the chat. A long-running tool is
 * shown as running, not as a stuck chat.
 */
export function inFlightText(s: ChatSession | undefined, now: number): string | null {
  if (!s) return null;
  const op = opInFlight(s);
  const heard = s.lastAt ? ` Last heard from ${relativeTime(s.lastAt, now)}.` : '';
  if (op) return `The agent is running ${op.tool}, for ${durationText(now - op.since)}.${heard}`;
  const turn = s.view.turn;
  if (turn && turn.state !== 'ended') return `The agent is working.${heard}`;
  return null;
}

/** The kernel's refusals a waiting message waits out (`Behind::Kernel`). */
const KERNEL_WAITS: Table = {
  busy: 'the session is busy, and it is sent when it can take it',
  stale: 'the session changed as it was sent; it is sent again',
  steer_pending: 'your earlier steer has not been read yet',
  no_running_turn: 'the turn ended as it was sent; it goes as the next turn',
};

/** Why a message waits (docs/app.md section 4.5, "(held by the gateway)"). */
function behindText(m: Extract<OutboxMessage, { state: 'waiting' }>): string {
  const b = m.behind;
  if (m.as_turn && b.reason === 'queued') {
    return 'Not sent: the turn ended first. It goes as the next turn.';
  }
  switch (b.reason) {
    case 'queued':
      return 'Waiting to be sent.';
    case 'earlier_message':
      return 'Waiting behind your earlier message.';
    case 'pending_steer':
      return 'Waiting behind your earlier message: the agent takes one steer at a time.';
    case 'turn':
      return 'Waiting for the current turn to end: it cannot take a message now.';
    case 'kernel':
      return Object.hasOwn(KERNEL_WAITS, b.code)
        ? `Waiting: ${KERNEL_WAITS[b.code]}.`
        : `Waiting: ${describeRefusal({ source: 'command', code: b.code }).text}`;
    case 'gateway':
      return `Waiting: ${describeRefusal({ source: 'gateway', code: b.code }).text}`;
  }
}

/** How a sent message ended. */
const OUTCOMES: Table = {
  turn: 'Sent.',
  taken: 'Read during this turn',
  became_turn: 'Read. It is now the next turn.',
  discarded: 'Not read: the agent was restarted.',
  delivery_unknown: 'The kernel restarted while sending.',
  not_followed: 'Sent. The chat shows what became of it.',
};

/** What became of one of the owner's messages, in words (docs/app.md section 4.5's table). */
export function messageSentence(m: OutboxMessage): string {
  switch (m.state) {
    case 'waiting':
      return behindText(m);
    case 'sending':
      return m.lost
        ? 'Sending: the answer was lost, so it is sent again. It cannot arrive twice.'
        : 'Sending';
    case 'steered':
      return 'Sent. The agent takes it at its next step.';
    case 'sent':
      return pick(OUTCOMES, m.outcome, 'Sent, with an outcome');
    case 'kept':
      return m.unsettled
        ? 'Kept back by your stop. It may already have been sent: send it to settle it.'
        : 'Kept back by your stop. Send it, or take it back.';
    case 'refused':
      return m.code === 'no_effect'
        ? 'Not sent: the kernel had nothing to do with it.'
        : `Not sent: ${describeRefusal({ source: 'command', code: m.code }).text}`;
    case 'taken_back':
      return 'Taken back.';
  }
}

/** A message this device has not yet handed to the gateway, in words. */
export function pendingSentence(p: PendingMessage): string {
  if (!p.refusal) return 'Sending';
  const { text } = describeRefusal(p.refusal);
  return p.retries
    ? `Not sent yet: ${text} It is sent when the connection returns.`
    : `Not sent: ${text}`;
}

/** A stop and its hold, in words, with what the owner can do next. */
export interface StopReport {
  lines: string[];
  /** Some command has no answer, or its answer was lost: sending the stop again completes it. */
  canComplete: boolean;
  /** The kernel refused a command: a new stop is needed. */
  refused: boolean;
  /** "Stop everything" was asked for. */
  everything: boolean;
  /** Complete: the turn has ended (or the instance is stopped) and the hold is recorded and confirmed. */
  complete: boolean;
}

/** What one stop command is, for its sentence. */
const stopWhat = (c: StopCommand) =>
  stopMethod(c) === 'session.restart' ? 'the restart' : 'the cancel of the turn';

export function describeStop(
  h: Hold,
  s: ChatSession | undefined,
  /** The service whose background run this is, if it is one. */
  run?: string,
): StopReport {
  const lines = [
    // The hold is the gateway's. A run's service sends its work straight to
    // the kernel, which has no hold, so a stop ends only what runs now.
    run
      ? `Stopped for now. The hold does not reach ${run}: it can start another turn here.`
      : 'Held: nothing from other chats or services starts this chat, and your waiting messages are kept back, until you write or lift the hold.',
  ];
  let canComplete = false;
  let refused = false;
  let forwarded = true;
  const held = h.recorded && !h.unconfirmed;
  const everything = h.commands.some((c) => stopMethod(c) === 'session.restart');
  if (!h.recorded) {
    lines.push('Stop incomplete: the hold is not recorded in the gateway’s store yet.');
  }
  if (h.unconfirmed) {
    lines.push('Stop incomplete: services have not confirmed the hold.');
  }
  for (const c of h.commands) {
    const o = stopOutcome(c.answer);
    switch (o.kind) {
      case 'none':
        forwarded = false;
        canComplete = true;
        lines.push(`Stop incomplete: ${stopWhat(c)} has not been sent to the kernel.`);
        break;
      case 'gateway':
        forwarded = false;
        canComplete = true;
        lines.push(`Stop incomplete: ${stopWhat(c)} did not reach the kernel. ${describeRefusal(o.refusal).text}`);
        break;
      case 'refused':
        refused = true;
        lines.push(`Stop incomplete: the kernel refused ${stopWhat(c)}. ${describeRefusal(o.refusal).text}`);
        break;
      case 'no_effect':
        if (stopMethod(c) === 'turn.cancel') lines.push('The turn had already ended: nothing was cancelled.');
        break;
      case 'admitted':
        break;
    }
  }
  let complete = false;
  const v = s?.view;
  if (everything) {
    if (v?.state === 'quiesced') {
      complete = forwarded && !refused && held;
      lines.push('Stopped: the agent and every process it started have ended.');
    } else if (v?.state === 'unavailable') {
      lines.push(
        `Could not be shown stopped: ${pick(UNAVAILABLE_REASONS, v.unavailable_reason, 'a reason')}.`,
      );
    } else if (forwarded && !refused) {
      lines.push('Stopping: waiting for the kernel to show every process stopped.');
    }
  } else if (!v?.turn || v.turn.state === 'ended') {
    complete = forwarded && !refused && held;
    if (forwarded && !refused) {
      lines.push('Stopped talking. Processes an interrupted tool started may still be running.');
    }
  } else if (forwarded && !refused) {
    lines.push('Stopping the turn…');
  }
  return { lines, canComplete, refused, everything, complete };
}

const OP_STATUS: Record<OpStatus, string> = {
  proposed: 'Proposed',
  awaiting_approval: 'Waiting for you',
  dispatching: 'Running…',
  completed: 'Done',
  failed: 'Failed',
  denied: 'Denied',
  cancelled: 'Cancelled',
  interrupted: 'Interrupted',
  outcome_unknown: 'Outcome unknown',
  unknown_acknowledged: 'Outcome unknown, acknowledged',
  reconciled: 'Reconciled',
};

export function opStatusText(row: Extract<TranscriptItem, { kind: 'op' }>): string {
  if (row.status === 'denied' && row.reason) {
    return `Denied: ${pick(DENY_REASONS, row.reason, 'a reason')}`;
  }
  if (row.status === 'outcome_unknown' && row.reason) {
    return `Outcome unknown: ${pick(UNKNOWN_REASONS, row.reason, 'a reason')}`;
  }
  return OP_STATUS[row.status];
}

/** The one-line state of a chat, in words (section 4.4). Never folds "waiting for you" into "working". */
export function chatStateText(s: ChatSession): string {
  const v = s.view;
  switch (v.state) {
    case 'opening':
      return 'Starting';
    case 'stopping':
      return 'Stopping';
    case 'quiesced':
      return 'Stopped';
    case 'unavailable':
      return 'Could not be shown stopped';
    case 'closed':
      return 'Closed';
    case 'abandoned':
      return 'Abandoned';
    case 'open':
      break;
  }
  if (v.awaiting_approval) return 'Waiting for you';
  if (v.outcome_unknown) return 'Needs you: an outcome is unknown';
  if (v.turn?.state === 'cancelling') return 'Stopping the turn';
  if (v.turn?.state === 'running' || v.turn?.state === 'waiting') {
    const tool = runningTool(s);
    return tool ? `Working: ${tool}` : 'Working';
  }
  return 'Idle';
}

/** What a session has spent of its budget, in words. A part not known is said so. */
export function budgetText(v: SessionView): string {
  if (v.budget === undefined) return 'Budget not known';
  const of = `${v.budget} ${v.budget === 1 ? 'request' : 'requests'}`;
  return v.spent === undefined ? `Budget ${of}, spent not known` : `${v.spent} of ${of} used`;
}

/** Whether a chat's state is one the owner must act on. */
export function needsOwner(s: ChatSession): boolean {
  return s.view.awaiting_approval || s.view.outcome_unknown || s.view.state === 'unavailable';
}

/** The tool running now, if one is. */
export function runningTool(s: ChatSession): string | undefined {
  for (let i = s.items.length - 1; i >= 0; i--) {
    const row = s.items[i];
    if (row.kind === 'op' && row.status === 'dispatching') return row.tool;
    if (row.kind === 'turn_end') return undefined;
  }
  return undefined;
}

/** A transcript line for a session event. */
export function noticeText(type: string, detail?: string): string {
  switch (type) {
    case 'session.opening':
      return 'Starting the agent again.';
    case 'session.stopping':
      return `Stopping: ${pick(STOP_CAUSES, detail, 'a cause')}.`;
    case 'session.quiesced':
      return 'Stopped. The chat starts again when you next write.';
    case 'session.unavailable':
      return `Could not be shown stopped: ${pick(UNAVAILABLE_REASONS, detail, 'a reason')}.`;
    case 'session.closed':
      return 'Closed.';
    case 'session.abandoned':
      return 'Abandoned.';
    case 'session.mode_changed':
      return `Mode changed to ${detail === 'ask' ? 'Ask' : detail === 'agent' ? 'Agent' : detail === 'auto' ? 'Auto' : (detail ?? 'unknown')}.`;
    case 'session.close_requested':
      return 'Closing was requested.';
    case 'session.restart_requested':
      return 'A restart was requested.';
    case 'session.overrides_changed':
      return 'The chat’s tool permissions changed.';
    case 'grant.revoked':
      return 'The chat’s grant was revoked.';
    case 'budget.refused':
      return 'A model request was refused: the budget is spent.';
    case 'relay.upstream_refused':
      return `The model provider refused a request${detail ? ` (${detail})` : ''}.`;
    case 'adapter.protocol_violation':
      return 'The agent broke its protocol.';
    default:
      return `Event ${type}.`;
  }
}

export function turnEndText(reason: string): string {
  return pick(TURN_END_REASONS, reason, 'Ended, for a reason');
}

/** Who an input came from, when it was not the owner (section 4.5). */
export function originText(origin: string): string | null {
  if (origin === 'owner') return null;
  if (origin.startsWith('agent:')) return `From another chat (${origin.slice(6)})`;
  if (origin.startsWith('service:')) return `From ${origin.slice(8)}`;
  return `From ${origin}`;
}

/** "just now", "5m ago", "3h ago", "2d ago" (today's formatRelativeTime). */
export function relativeTime(at: number, now: number): string {
  const s = Math.max(0, Math.floor((now - at) / 1000));
  if (s < 60) return 'just now';
  if (s < 3600) return `${Math.floor(s / 60)}m ago`;
  if (s < 86_400) return `${Math.floor(s / 3600)}h ago`;
  return `${Math.floor(s / 86_400)}d ago`;
}
