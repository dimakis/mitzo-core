// An operation waiting for the owner, as today's PermissionBanner shows it:
// a sheet over the composer. The kernel keeps the approval, so the card has
// no timer of its own: it shows when the kernel will deny it, and goes away on
// the event that answers it, from this device or another (docs/app.md 4.3).

import { useChat, actionKey } from '../../data/chat/store';
import type { TranscriptItem } from '../../data/chat/model';
import { asText } from './Transcript';
import { ActionOutcome } from './ActionOutcome';

type OpRow = Extract<TranscriptItem, { kind: 'op' }>;

function expiry(at: number): string {
  if (!at) return '';
  return `Expires ${new Date(at).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' })}`;
}

export function ApprovalCard({
  session,
  op,
  count,
}: {
  session: string;
  op: OpRow;
  /** How many approvals are waiting in this session. */
  count: number;
}) {
  const key = actionKey.op(session, op.op);
  const action = useChat((s) => s.actions[key]);
  const approve = useChat((s) => s.approve);
  const reject = useChat((s) => s.reject);
  const sending = action?.state === 'sending';
  const args = op.arguments === undefined ? undefined : asText(op.arguments);
  return (
    <section
      className={`perm-banner${op.effectful ? ' perm-banner--elevated' : ''}`}
      aria-label="Approval required"
    >
      <div className="perm-banner-heading">
        <span className="perm-banner-eyebrow">
          Approval required{count > 1 ? ` (1 of ${count})` : ''}
        </span>
        {op.approval && <span className="perm-banner-timer">{expiry(op.approval.expiresAt)}</span>}
      </div>
      <div className="perm-banner-info">
        <h2 className="perm-banner-tool">{op.tool}</h2>
        <span className={`perm-banner-tier${op.effectful ? ' perm-banner-tier--elevated' : ''}`}>
          {op.effectful ? 'Changes things' : 'Read only'}
        </span>
        <details className="approval-request-details perm-banner-details" open>
          <summary>Request details</summary>
          <pre className="perm-banner-input">{args ?? '(arguments not shown to this reader)'}</pre>
        </details>
      </div>
      <div className="perm-banner-actions">
        {sending && (
          <p className="perm-banner-response" role="status">
            Sending response…
          </p>
        )}
        <ActionOutcome actionKey={key} className="perm-banner-response" />
        <button
          type="button"
          className="perm-banner-btn perm-banner-btn--once"
          disabled={sending}
          onClick={() => void approve(session, op.op)}
        >
          Approve
        </button>
        <button
          type="button"
          className="perm-banner-btn perm-banner-btn--deny"
          disabled={sending}
          onClick={() => void reject(session, op.op)}
        >
          Reject
        </button>
      </div>
    </section>
  );
}
