// Needs-you lists in the gateway's shape (apps/gateway `needs_you::View`),
// for tests. Made here, not copied from any real index.

import type { NeedsYouItem, NeedsYouView } from '../gateway';

export const approvalItem = (session = '1', op = 'g1.1', approval = '1'): NeedsYouItem => ({
  id: `approval_waiting:${session}:${op}`,
  kind: 'approval_waiting',
  group: 'blocking',
  reason: 'awaiting_approval',
  since: 1_796_950_006_000,
  cursor: 'c1.6.0',
  session,
  session_revision: 6,
  mode: 'agent',
  detail: {
    op,
    approval,
    turn: '1'.repeat(32),
    tool: 'Bash',
    op_kind: 'native',
    class: 'effectful',
    expires_at: 1_797_000_000_000,
    shown: [],
  },
  resolve: [
    { by: 'command', command: { method: 'op.approve', session, op, approval } },
    { by: 'command', command: { method: 'op.reject', session, op, approval } },
  ],
});

export const budgetItem = (session = '2'): NeedsYouItem => ({
  id: `model_access:${session}`,
  kind: 'model_access',
  group: 'blocking',
  reason: 'session_budget',
  since: 1_796_950_007_000,
  cursor: 'c1.7.0',
  session,
  session_revision: 4,
  mode: 'agent',
  detail: { budget: 10, spent: 10 },
  resolve: [
    {
      by: 'command',
      command: { method: 'budget.set_session', session, expect: 4 },
      needs: ['value'],
    },
  ],
});

/** The provider refused the credential of `account`, which the chat runs on. */
export const refusedItem = (session = '1', account = 'personal'): NeedsYouItem => {
  const restart = { method: 'session.restart', session, expect: 4 };
  return {
    id: `model_access:${session}`,
    kind: 'model_access',
    group: 'blocking',
    reason: 'credential_refused',
    since: 1_796_950_007_000,
    cursor: 'c1.7.0',
    session,
    session_revision: 4,
    mode: 'agent',
    detail: { resets_at: null, account },
    resolve: [
      { by: 'outside', action: 'sign_in_again' },
      { by: 'command', command: restart },
      { by: 'command', command: { ...restart, start: 'fresh' }, needs: ['account'] },
    ],
  };
};

export const storageItem = (): NeedsYouItem => ({
  id: 'storage_near_bound',
  kind: 'storage_near_bound',
  group: 'decision',
  reason: 'threshold',
  since: 1_796_950_001_000,
  cursor: 'c1.1.0',
  detail: { percent: 90 },
  resolve: [{ by: 'outside', action: 'raise_storage_bound' }],
});

/** An operation whose outcome is unknown, after a restart lost its agent. */
export const unknownItem = (session = '1', op = 'g1.1'): NeedsYouItem => ({
  id: `outcome_unknown:${session}:${op}`,
  kind: 'outcome_unknown',
  group: 'blocking',
  reason: 'harness_lost',
  since: 1_796_950_008_000,
  cursor: 'c1.8.0',
  session,
  session_revision: 8,
  mode: 'agent',
  detail: { op, turn: '1'.repeat(32), tool: 'Bash', locality: 'native' },
  resolve: [{ by: 'command', command: { method: 'op.acknowledge', session, op } }],
});

/** Effects that may be half done: the next effectful action asks first. */
export const recoveryHoldItem = (session = '1'): NeedsYouItem => ({
  id: `recovery_hold:${session}`,
  kind: 'recovery_hold',
  group: 'decision',
  reason: 'at_risk',
  since: 1_796_950_008_000,
  cursor: 'c1.8.0',
  session,
  session_revision: 8,
  mode: 'agent',
  detail: { ops: ['g1.1'] },
  resolve: [{ by: 'outside', action: 'answer_next_effectful_approval' }],
});

/** A session the kernel could not show stopped. */
export const unavailableItem = (session = '1', expect = 8): NeedsYouItem => ({
  id: `session_unavailable:${session}`,
  kind: 'session_unavailable',
  group: 'blocking',
  reason: 'not_quiesced',
  since: 1_796_950_008_000,
  cursor: 'c1.8.0',
  session,
  session_revision: expect,
  mode: 'agent',
  detail: {},
  resolve: [
    { by: 'command', command: { method: 'session.retry_containment', session, expect } },
    { by: 'command', command: { method: 'session.abandon', session, expect } },
  ],
});

export function viewOf(
  items: NeedsYouItem[],
  cursor = 'c1.7.0',
  health: 'ok' | 'couldnt_check' = 'ok',
  code?: string,
): NeedsYouView {
  return {
    sources: [{ source: 'kernel', cursor, health, ...(code ? { code } : {}) }],
    items,
  };
}
