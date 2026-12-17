// Words for what the kernel records about a chat: one function per surface
// (docs/app.md sections 4.4 and 4.5). Every reason in the kernel's closed
// lists that a chat shows has text here; `describe.test.ts` checks them
// against schemas/client/v1. An unknown value is named, never blank.

import { describeRefusal } from '../refusals';
import type { ChatSession, OpStatus, SteerStatus, TranscriptItem } from './model';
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
      return 'Not sent: the turn ended first.';
    case 'discarded':
      return pick(DISCARD_CAUSES, cause, 'Not read, for a reason');
    case 'delivery_unknown':
      return 'The kernel restarted while sending.';
  }
}

/** Whether a steer's outcome leaves the owner to decide whether to send it again. */
export function steerNeedsOwner(status: SteerStatus): boolean {
  return status === 'discarded' || status === 'delivery_unknown' || status === 'not_delivered';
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
