// Words for the Needs-you list: one title for each kind of item (a row of
// the kernel's table of what needs the owner), one sentence for each reason
// those items carry, a label for each command that resolves one, and the
// sources' health. An unknown value is named, never blank.

import { UNAVAILABLE_REASONS, UNKNOWN_REASONS } from '../chat/describe';
import type { NeedsYouItem, NeedsYouSource, Resolve } from '../gateway';
import { describeRefusal } from '../refusals';

type Table = Record<string, string>;

const pick = (table: Table, v: string | undefined, what: string): string =>
  v !== undefined && Object.hasOwn(table, v)
    ? table[v]
    : `${what} this version of Mitzo does not know (${v ?? 'none'})`;

/** The gateway's item kinds (`needs_you::ItemKind`), in the kernel table's order. */
export const KIND_TITLES: Table = {
  approval_waiting: 'Approval waiting',
  approval_expired: 'Expired, not answered',
  outcome_unknown: 'Outcome unknown',
  recovery_hold: 'Recovery hold',
  session_unavailable: 'Could not be shown stopped',
  cannot_take_turn: 'Cannot take a turn',
  model_access: 'Model access refused',
  daily_cap: 'Daily cap reached',
  storage_near_bound: 'Storage nearly full',
  self_test_failed: 'Self-test failed',
};

/** The reasons of `model_access`: `budget_refusal` and `upstream_refusal`. */
export const ACCESS_REASONS: Table = {
  session_budget: 'This chat has spent its budget.',
  credential_refused: 'The model provider refused the credential.',
  permission_refused: 'The credential is not allowed to do this.',
  credential_expired: 'The model credential has expired.',
  limit_reached: 'The account’s usage limit is reached.',
};

/** What each item is waiting for, in one sentence. */
export function itemSentence(item: NeedsYouItem): string {
  const d = item.detail;
  const tool = typeof d.tool === 'string' ? d.tool : 'A tool';
  switch (item.kind) {
    case 'approval_waiting':
      return `${tool} is waiting for your approval.`;
    case 'approval_expired':
      return `${tool} was denied when its approval expired. The agent went on without it.`;
    case 'outcome_unknown':
      return `It is not known whether ${tool} took effect: ${pick(UNKNOWN_REASONS, item.reason, 'a reason')}. No new turn starts until you acknowledge it.`;
    case 'recovery_hold':
      return 'Something may have been left half done. The next action with an effect will ask you first.';
    case 'session_unavailable':
      return `The chat cannot go on: ${pick(UNAVAILABLE_REASONS, item.reason, 'a reason')}.`;
    case 'cannot_take_turn':
      return d.cause === 'owner'
        ? 'You revoked this chat’s grant. It can only be closed.'
        : 'This chat’s grant expired. It can only be closed.';
    case 'model_access': {
      const why = pick(ACCESS_REASONS, item.reason, 'A refusal');
      if (item.reason === 'session_budget' && typeof d.budget === 'number') {
        return `${why} Budget: ${d.budget.toLocaleString()} model requests${typeof d.spent === 'number' ? `, ${d.spent.toLocaleString()} used` : ''}.`;
      }
      return typeof d.account === 'string' ? `${why} Account: ${d.account}.` : why;
    }
    case 'daily_cap':
      return `The installation reached its daily cap on model requests${typeof d.cap === 'number' ? `: ${d.cap.toLocaleString()}` : ''}.`;
    case 'storage_near_bound':
      return `The kernel’s store is ${typeof d.percent === 'number' ? `${d.percent}%` : 'nearly'} full.`;
    case 'self_test_failed':
      return 'The kernel’s self-test failed. Nothing starts until it passes.';
    default:
      return `An item this version of Mitzo does not know (${item.kind}).`;
  }
}

export function kindTitle(kind: string): string {
  return pick(KIND_TITLES, kind, 'An item');
}

/** Labels for the commands an item can carry. */
export const COMMAND_LABELS: Table = {
  'op.approve': 'Approve',
  'op.reject': 'Reject',
  'op.acknowledge': 'Acknowledge',
  'session.retry_containment': 'Retry',
  'session.abandon': 'Abandon',
  'session.close': 'Close the chat',
  'session.restart': 'Restart the agent',
  'budget.set_session': 'Set the budget',
  'budget.set_cap': 'Set the daily cap',
};

/** Words for what the owner does outside the kernel. */
export const OUTSIDE_TEXT: Table = {
  sign_in_again: 'Sign in again on the Mac, then restart the agent.',
  answer_next_effectful_approval: 'Answer the next approval in this chat.',
  wait_for_reset: 'Wait for the limit to reset',
  wait_for_next_day: 'Or wait for the next day.',
  raise_storage_bound: 'Raise the store’s bound on the machine.',
  repair_self_test: 'Repair the machine and restart the kernel.',
};

export function resolveLabel(r: Resolve): string {
  if (r.by === 'command' && r.command.method === 'session.restart' && r.needs?.includes('account')) {
    return 'Continue on another account';
  }
  if (r.by === 'command') return pick(COMMAND_LABELS, r.command.method, 'A command');
  if (r.by === 'application') {
    return r.action === 'ask_again' ? 'Ask again' : r.action === 'not_needed' ? 'Not needed' : r.action;
  }
  const text = pick(OUTSIDE_TEXT, r.action, 'A step');
  return r.until ? `${text} (${new Date(r.until).toLocaleString()}).` : text;
}

/** A source's health in words, or null when it was checked. */
export function sourceText(s: NeedsYouSource): string | null {
  if (s.health === 'ok') return null;
  const why =
    s.code === 'not_started'
      ? 'not checked yet.'
      : describeRefusal({ source: 'gateway', code: s.code ?? 'kernel_unreachable' }).text;
  return `Couldn’t check the ${s.source}: ${why} Showing what it said last.`;
}
