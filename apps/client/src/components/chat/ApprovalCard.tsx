// An operation waiting for the owner, as today's PermissionBanner shows it:
// a sheet over the composer and a phone's tab bar, outside the chat's own
// layer, which is under that bar. The kernel keeps the approval, so the card has
// no timer of its own: it shows when the kernel will deny it, and goes away on
// the event that answers it, from this device or another (docs/app.md 4.3).

import { useEffect, useMemo, useRef } from 'react';
import { createPortal } from 'react-dom';
import { useSearchParams } from 'react-router-dom';
import { useChat, actionKey, modeChanging } from '../../data/chat/store';
import {
  pendingApprovals,
  type ChatSession,
  type Mode,
  type TranscriptItem,
} from '../../data/chat/model';
import { ActionOutcome } from './ActionOutcome';
import { ApprovalRequestSummary } from './ApprovalRequestSummary';

type OpRow = Extract<TranscriptItem, { kind: 'op' }>;

/**
 * When the kernel will deny it. Approvals wait a day by policy, so the day is
 * shown whenever it is not today: "Expires 14:05" would read as already past.
 */
export function expiry(at: number, now: Date = new Date()): string {
  if (!at) return '';
  const when = new Date(at);
  const time = when.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
  if (when.toDateString() === now.toDateString()) return `Expires ${time}`;
  const day = when.toLocaleDateString(undefined, { weekday: 'short', day: 'numeric', month: 'short' });
  return `Expires ${day}, ${time}`;
}

/** The harnesses' shell tools: a native call of one of these runs a shell command. */
const SHELL_TOOLS = new Set(['Bash', 'shell', 'exec_command', 'local_shell']);
/** And those that edit a file. */
const EDIT_TOOLS = new Set(['Write', 'Edit', 'StrReplace', 'NotebookEdit', 'apply_patch']);

/** Whether the card offers "Switch this chat to Auto" (docs/app.md section 4.3). */
export function offersAuto(op: OpRow, mode: Mode): boolean {
  return mode === 'agent' && op.native && SHELL_TOOLS.has(op.tool);
}

/** What kind of tool asks, in the words and colours of today's card. */
const TIERS = {
  safe: 'Read only',
  standard: 'File edit',
  elevated: 'Shell Access',
  unknown: 'External tool',
};

export function tierOf(op: OpRow): keyof typeof TIERS {
  if (!op.effectful) return 'safe';
  if (op.native && SHELL_TOOLS.has(op.tool)) return 'elevated';
  if (op.native && EDIT_TOOLS.has(op.tool)) return 'standard';
  return 'unknown';
}

export function ApprovalCard({
  session,
  op,
  count,
  mode,
  opened = false,
}: {
  session: string;
  op: OpRow;
  /** How many approvals are waiting in this session. */
  count: number;
  /** The chat's mode. */
  mode: Mode;
  /** Opened from a link that names it: focused. */
  opened?: boolean;
}) {
  const key = actionKey.op(session, op.op);
  const modeKey = actionKey.modeCard(session);
  const action = useChat((s) => s.actions[key]);
  const approve = useChat((s) => s.approve);
  const reject = useChat((s) => s.reject);
  const setMode = useChat((s) => s.setMode);
  // A change from the header or from here: one mode change at a time.
  const switching = useChat((s) => modeChanging(s, session));
  const sending = action?.state === 'sending';
  const tier = tierOf(op);
  // A write to GitHub is approved only as it is shown, whole.
  const unseen = op.write === true && op.arguments === undefined;
  const ref = useRef<HTMLElement>(null);
  useEffect(() => {
    if (opened) ref.current?.focus();
  }, [opened]);
  return createPortal(
    <section
      ref={ref}
      tabIndex={-1}
      className={`perm-banner perm-banner--${tier}`}
      aria-label="Approval required"
      aria-busy={sending}
    >
      <div className="perm-banner-heading">
        <span className="perm-banner-eyebrow">
          Approval required{count > 1 ? ` (1 of ${count})` : ''}
        </span>
        {op.approval && <span className="perm-banner-timer">{expiry(op.approval.expiresAt)}</span>}
      </div>
      <div className="perm-banner-info">
        <h2 className="perm-banner-tool">{op.tool}</h2>
        <span className={`perm-banner-tier perm-banner-tier--${tier}`}>{TIERS[tier]}</span>
        <ApprovalRequestSummary key={op.op} tool={op.tool} args={op.arguments} />
        <p className="perm-banner-scope">
          {unseen
            ? 'This request could not be shown, so it can only be rejected here.'
            : 'Approve covers only the displayed request.'}
        </p>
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
          disabled={sending || unseen}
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
        {offersAuto(op, mode) && (
          <>
            {/* A mode change: the kernel then revalidates this approval under Auto. */}
            <button
              type="button"
              className="perm-banner-btn perm-banner-btn--auto"
              disabled={sending || switching}
              onClick={() => void setMode(session, 'auto', modeKey)}
            >
              Switch this chat to Auto
            </button>
            <ActionOutcome actionKey={modeKey} className="perm-banner-response" />
          </>
        )}
      </div>
    </section>,
    document.body,
  );
}

/** The card of a session's approvals: the one `?approval=` names, else the oldest. */
export function PendingApproval({ session, mode }: { session: string; mode: Mode }) {
  const chat: ChatSession | undefined = useChat(
    (s) => s.transcripts[session]?.chats.sessions[session],
  );
  const approvals = useMemo(() => (chat ? pendingApprovals(chat) : []), [chat]);
  const named = useSearchParams()[0].get('approval');
  const op = approvals.find((a) => a.op === named) ?? approvals[0];
  return op ? (
    <ApprovalCard
      session={session}
      op={op}
      count={approvals.length}
      mode={mode}
      opened={op.op === named}
    />
  ) : null;
}
