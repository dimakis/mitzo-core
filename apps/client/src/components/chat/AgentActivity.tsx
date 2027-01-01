// A run of tool calls under one line, from today's
// components/AgentActivity.tsx: open while the agent works, folded once it has
// replied, and the owner's own choice kept until then. What the owner can act
// on (an approval that expired, an answer that came too late) stays outside
// the fold, where today's setup cards are, so it is never hidden.

import { Fragment, memo, useId, useLayoutEffect, useRef, useState } from 'react';
import { askAgainId } from '../../data/chat/outbox';
import { actionKey, selectChat, useChat, wasAskedAgain } from '../../data/chat/store';
import { activityCounts, activityPreview, opTone, type OpItem } from './activity';
import { ActionOutcome } from './ActionOutcome';
import { Icon } from './Icon';
import { ToolPill } from './ToolPill';
import { summarizeToolInput } from './toolText';

/**
 * An approval that expired, not answered (docs/app.md section 4.3): "Ask
 * again" submits one standard turn asking the agent to repeat the request.
 * Approving after expiry is not offered: the kernel has no such command.
 */
function AskAgain({ session, op, named }: { session: string; op: OpItem; named: boolean }) {
  const key = actionKey.ask(session, op.op);
  const askAgain = useChat((s) => s.askAgain);
  // Asked here, or found in the log (another device, or before a reload).
  const asked = useChat((s) => {
    const chat = selectChat(s, session);
    return (
      s.askedAgain[key] === true || (chat !== undefined && wasAskedAgain(chat, op.op, op.tool))
    );
  });
  // An ask already on its way to the gateway: the outbox's row below the
  // transcript says what became of it.
  const busy = useChat((s) => s.outbox.pending[askAgainId(session, op.op)] !== undefined);
  return (
    <div className="chat-command-meta" role="status" data-tone={asked ? undefined : 'warning'}>
      <span>
        {named && `${op.tool}: `}Expired, not answered.{asked && ' Asked the agent again.'}
      </span>
      {!asked && (
        <button
          type="button"
          disabled={busy}
          onClick={() => void askAgain(session, op.op, op.tool)}
        >
          Ask again
        </button>
      )}
    </div>
  );
}

interface Props {
  session: string;
  ops: OpItem[];
  replied: boolean;
}

/** The fold makes a new array for each event, with the same operations in it (FE-05). */
const sameRow = (a: Props, b: Props) =>
  a.session === b.session &&
  a.replied === b.replied &&
  a.ops.length === b.ops.length &&
  a.ops.every((op, i) => op === b.ops[i]);

export const AgentActivity = memo(function AgentActivity({ session, ops, replied }: Props) {
  const [choice, setChoice] = useState<{ replied: boolean; open: boolean } | null>(null);
  // The owner's choice holds within a phase; the first reply starts a new, folded one.
  const open = choice?.replied === replied ? choice.open : !replied;
  const id = useId();
  const header = useRef<HTMLButtonElement>(null);
  const focusInside = useRef(false);
  useLayoutEffect(() => {
    if (!open && focusInside.current) {
      header.current?.focus({ preventScroll: true });
      focusInside.current = false;
    }
  }, [open]);

  const latest = ops[ops.length - 1];
  const preview = activityPreview(latest, summarizeToolInput(latest.tool, latest.arguments));
  const { quiet, errors } = activityCounts(ops);
  const active = ops.some((op) => opTone(op) === 'pending');
  const label = ['Activity: ' + preview, ...quiet, active && 'Running', ...errors];
  return (
    <div className="agent-activity">
      {ops.map((op) => (
        <Fragment key={op.op}>
          {/* The card shows its own outcome; once it has left, a late answer's shows here. */}
          {!op.approval && (
            <ActionOutcome actionKey={actionKey.op(session, op.op)} className="chat-command-meta" />
          )}
          {op.status === 'denied' && op.reason === 'expired' && (
            <AskAgain session={session} op={op} named={ops.length > 1} />
          )}
        </Fragment>
      ))}
      <button
        ref={header}
        type="button"
        className="agent-activity-header"
        aria-label={label.filter(Boolean).join(' · ')}
        aria-expanded={open}
        aria-controls={id}
        onClick={() => setChoice({ replied, open: !open })}
      >
        <Icon name={active ? 'running' : 'layers'} size={16} />
        <span className="agent-activity-label">Activity</span>
        <span className="agent-activity-preview">{[preview, ...quiet].join(' · ')}</span>
        {errors.length > 0 && <span className="agent-activity-error">{errors.join(' · ')}</span>}
        <Icon name={open ? 'down' : 'forward'} size={16} />
      </button>
      {open && (
        <div
          id={id}
          className="agent-activity-details"
          onFocusCapture={() => {
            focusInside.current = true;
          }}
          onBlurCapture={(e) => {
            focusInside.current = e.currentTarget.contains(e.relatedTarget);
          }}
        >
          {ops.map((op) => (
            <ToolPill key={op.op} op={op} />
          ))}
        </div>
      )}
    </div>
  );
}, sameRow);
