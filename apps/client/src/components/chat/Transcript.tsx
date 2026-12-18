// The transcript: the kernel's events for one session, one row each. Rows
// are memoised on their item, and the fold keeps an unchanged item's
// identity, so a new event renders only its own row (FE-05).

import { memo, useId, useLayoutEffect, useRef, useState } from 'react';
import { actionKey, selectChat, useChat, wasAskedAgain } from '../../data/chat/store';
import {
  noticeText,
  opStatusText,
  originText,
  steerNeedsOwner,
  steerSentence,
  turnEndText,
} from '../../data/chat/describe';
import type { TranscriptItem } from '../../data/chat/model';
import { ActionOutcome } from './ActionOutcome';
import { Icon } from './Icon';
import { Markdown } from './Markdown';

type Item<K extends TranscriptItem['kind']> = Extract<TranscriptItem, { kind: K }>;

function formatTime(at: number): string {
  if (!at) return '';
  return new Date(at).toLocaleString(undefined, {
    day: 'numeric',
    month: 'short',
    hour: '2-digit',
    minute: '2-digit',
  });
}

/** Content or arguments as text: a string as it is, anything else as JSON. */
export function asText(v: unknown): string {
  if (typeof v === 'string') return v;
  try {
    return JSON.stringify(v, null, 2) ?? String(v);
  } catch {
    return String(v);
  }
}

function UserBubble({
  text,
  origin,
  at,
  children,
}: {
  text?: string;
  origin: string;
  at: number;
  children?: React.ReactNode;
}) {
  const from = originText(origin);
  return (
    <div className="chat-user-request">
      <div className="msg-bubble-group msg-bubble-group--user">
        <div
          className={`msg-bubble msg-bubble--user${from ? ' msg-bubble--from' : ''}`}
          aria-label={from ?? 'Message from you'}
        >
          {from && <span className="msg-bubble-origin">{from}</span>}
          <div className="msg-bubble-content">{text ?? '(content not shown to this reader)'}</div>
          <div className="msg-bubble-footer msg-bubble-footer--user">
            <time className="msg-timestamp msg-timestamp--user" dateTime={new Date(at).toISOString()}>
              {formatTime(at)}
            </time>
          </div>
        </div>
      </div>
      {children}
    </div>
  );
}

function InputRow({ item }: { item: Item<'input'> }) {
  return (
    <UserBubble text={item.text} origin={item.origin} at={item.at}>
      {!item.started && (
        <div className="chat-command-meta" role="status">
          Waiting: the session takes it when it can.
        </div>
      )}
    </UserBubble>
  );
}

function SteerRow({ session, item }: { session: string; item: Item<'steer'> }) {
  const key = actionKey.steer(session, item.steer);
  const resendSteer = useChat((s) => s.resendSteer);
  const resent = useChat((s) => s.resentSteers[key] === true);
  // While its command is out, or uncertain (when the outcome line offers the
  // same-ID "Send again"), the row offers no second button.
  const pending = useChat((s) => {
    const a = s.actions[key]?.state;
    return a === 'sending' || a === 'uncertain';
  });
  const ownerDecides =
    steerNeedsOwner(item.status) && item.origin === 'owner' && item.text !== undefined;
  return (
    <UserBubble text={item.text} origin={item.origin} at={item.at}>
      <div
        className="chat-command-meta"
        role="status"
        data-tone={ownerDecides && !resent ? 'warning' : undefined}
      >
        <span>
          Steer: {steerSentence(item.status, item.cause)}
          {resent && ' Sent again as a new message.'}
        </span>
        {ownerDecides && !resent && !pending && (
          <button
            type="button"
            onClick={() => void resendSteer(session, item.steer)}
          >
            Send again
          </button>
        )}
      </div>
      {ownerDecides && <ActionOutcome actionKey={key} className="chat-command-meta" />}
    </UserBubble>
  );
}

function ContentRow({ item }: { item: Item<'content'> }) {
  if (item.contentKind === 'usage') return null;
  if (item.contentKind === 'compaction') {
    return (
      <div className="chat-compaction">
        <div className="chat-compaction-marker" role="note">
          <Icon name="compact" size={16} />
          <span>Context compacted</span>
        </div>
      </div>
    );
  }
  if (item.contentKind === 'assistant') {
    return (
      <div className="msg-turn">
        <div className="msg-bubble msg-bubble--assistant" aria-label="Message from Mitzo">
          <div className="msg-bubble-markdown">
            {item.body === undefined ? (
              <p>(content not shown to this reader)</p>
            ) : (
              <Markdown text={asText(item.body)} />
            )}
          </div>
          <div className="msg-bubble-footer">
            <time className="msg-timestamp" dateTime={new Date(item.at).toISOString()}>
              {formatTime(item.at)}
            </time>
          </div>
        </div>
      </div>
    );
  }
  // tool_use and tool_result belong to an operation's row when they name one.
  if (item.op && (item.contentKind === 'tool_use' || item.contentKind === 'tool_result')) {
    return null;
  }
  return (
    <div className="chat-status-message" role="note">
      <Icon name="clock" size={16} />
      <span>
        {item.contentKind === 'tool_use' || item.contentKind === 'tool_result'
          ? `${item.contentKind === 'tool_use' ? 'Tool call' : 'Tool result'}: ${asText(item.body ?? '')}`
          : `Output of a kind this version of Mitzo does not show (${item.contentKind}).`}
      </span>
    </div>
  );
}

function opTone(item: Item<'op'>): 'pending' | 'done' | 'error' | 'interrupted' | 'waiting' {
  switch (item.status) {
    case 'proposed':
    case 'dispatching':
      return 'pending';
    case 'awaiting_approval':
      return 'waiting';
    case 'completed':
    case 'reconciled':
      return 'done';
    case 'failed':
    case 'denied':
    case 'outcome_unknown':
      return 'error';
    default:
      return 'interrupted';
  }
}

function OpRow({ session, item }: { session: string; item: Item<'op'> }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const tone = opTone(item);
  const args = item.arguments === undefined ? undefined : asText(item.arguments);
  const oneLine = args?.replace(/\s+/g, ' ').slice(0, 200);
  return (
    <div className={`tool-pill tool-pill--${tone === 'pending' ? 'running' : tone}`}>
      <button
        type="button"
        className="tool-pill-header"
        aria-expanded={open}
        aria-controls={id}
        onClick={() => setOpen((o) => !o)}
      >
        <span className={`tool-pill-dot tool-pill-dot--${tone}`} />
        <span className="tool-pill-name">{item.tool}</span>
        {oneLine && <span className="tool-pill-input">{oneLine}</span>}
        <span className="tool-pill-status">{opStatusText(item)}</span>
        <span className="tool-pill-chevron">
          <Icon name={open ? 'down' : 'forward'} size={16} />
        </span>
      </button>
      {open && (
        <div id={id} className="tool-pill-detail">
          <div className="tool-pill-section">
            <section className="tool-result-content" aria-label="Input">
              <div className="tool-result-toolbar">
                <span className="tool-result-label">Input</span>
              </div>
              <div className="tool-result-body">
                <pre className="tool-result-text">{args ?? '(not shown to this reader)'}</pre>
              </div>
            </section>
          </div>
          {item.result !== undefined && (
            <div className="tool-pill-section">
              <section className="tool-result-content" aria-label="Result">
                <div className="tool-result-toolbar">
                  <span className="tool-result-label">Result</span>
                </div>
                <div className="tool-result-body">
                  <pre className="tool-result-text">{asText(item.result)}</pre>
                </div>
              </section>
            </div>
          )}
        </div>
      )}
      {/* The card shows its own outcome; once it has left, a late answer's shows here. */}
      {!item.approval && (
        <ActionOutcome actionKey={actionKey.op(session, item.op)} className="chat-command-meta" />
      )}
      {item.status === 'denied' && item.reason === 'expired' && (
        <AskAgain session={session} op={item.op} tool={item.tool} />
      )}
    </div>
  );
}

/**
 * An approval that expired, not answered (docs/app.md section 4.3): "Ask
 * again" submits one standard turn asking the agent to repeat the request.
 * Approving after expiry is not offered: the kernel has no such command.
 */
export function AskAgain({ session, op, tool }: { session: string; op: string; tool: string }) {
  const key = actionKey.ask(session, op);
  const askAgain = useChat((s) => s.askAgain);
  // Asked here, or found in the log (another device, or before a reload).
  const asked = useChat((s) => {
    const chat = selectChat(s, session);
    return s.askedAgain[key] === true || (chat !== undefined && wasAskedAgain(chat, op, tool));
  });
  // While an answer is lost, only "Send again" (the same command) is offered.
  const busy = useChat((s) => {
    const state = s.actions[key]?.state;
    return state === 'sending' || state === 'uncertain';
  });
  return (
    <div className="chat-command-meta" role="status" data-tone={asked ? undefined : 'warning'}>
      <span>
        Expired, not answered.{asked && ' Asked the agent again.'}
      </span>
      {!asked && (
        <button type="button" disabled={busy} onClick={() => void askAgain(session, op, tool)}>
          Ask again
        </button>
      )}
      <ActionOutcome actionKey={key} className="chat-command-meta" />
    </div>
  );
}

function StatusLine({ text, error }: { text: string; error?: boolean }) {
  return (
    <div className={`chat-status-message${error ? ' chat-status-message--error' : ''}`} role="note">
      <Icon name={error ? 'error' : 'clock'} size={16} />
      <span>{text}</span>
    </div>
  );
}

export const TranscriptRow = memo(function TranscriptRow({
  session,
  item,
}: {
  session: string;
  item: TranscriptItem;
}) {
  switch (item.kind) {
    case 'input':
      return <InputRow item={item} />;
    case 'steer':
      return <SteerRow session={session} item={item} />;
    case 'content':
      return <ContentRow item={item} />;
    case 'op':
      return <OpRow session={session} item={item} />;
    case 'turn_end':
      return item.reason === 'completed' ? null : (
        <StatusLine text={`${turnEndText(item.reason)}.`} error={item.reason !== 'cancelled'} />
      );
    case 'notice':
      return (
        <StatusLine
          text={noticeText(item.type, item.detail)}
          error={item.type === 'session.unavailable' || item.type === 'adapter.protocol_violation'}
        />
      );
    case 'unknown':
      return (
        <StatusLine text={`An event this version of Mitzo does not know (${item.type}).`} error />
      );
  }
});

/** The session's rows, kept scrolled to the end while the reader is there. */
export function Transcript({ session, items }: { session: string; items: TranscriptItem[] }) {
  const ref = useRef<HTMLDivElement>(null);
  const atEnd = useRef(true);
  useLayoutEffect(() => {
    const el = ref.current;
    if (el && atEnd.current) el.scrollTop = el.scrollHeight;
  }, [items]);
  return (
    <div
      ref={ref}
      className="chat-messages"
      role="log"
      aria-label="Conversation"
      onScroll={(e) => {
        const el = e.currentTarget;
        atEnd.current = el.scrollHeight - el.scrollTop - el.clientHeight < 48;
      }}
    >
      {items.length === 0 ? (
        <p className="chat-empty">Nothing in this chat yet.</p>
      ) : (
        items.map((item) => <TranscriptRow key={item.key} session={session} item={item} />)
      )}
    </div>
  );
}
