// The transcript: the kernel's events for one session, one row each. Rows
// are memoised on their item, and the fold keeps an unchanged item's
// identity, so a new event renders only its own row (FE-05).

import { memo, useId, useLayoutEffect, useRef, useState } from 'react';
import { askAgainId, messageOfCommand, sendAgainId, sendAgainIds } from '../../data/chat/outbox';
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
import { describeRefusal } from '../../data/refusals';
import { ActionOutcome } from './ActionOutcome';
import { Icon } from './Icon';
import { Markdown } from './Markdown';
import { OutboxRows, useUnsentCount } from './Outbox';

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

/**
 * What became of a steer the owner sent again: its message, by the IDs a
 * steer is sent again under, from this device's outbox, the gateway's, or
 * the transcript's row for it. A resend taken back is spent: only when
 * every ask was taken back does it say so.
 */
function useSentAgain(session: string, steer: string, asked: boolean): 'no' | 'sent' | 'taken_back' {
  return useChat((s) => {
    if (!asked) return 'no';
    const base = sendAgainId(session, steer);
    let takenBack = false;
    for (const id of sendAgainIds(session, steer)) {
      if (s.outbox.pending[id]) return 'sent';
      const m = s.outbox.messages[id];
      if (m) {
        if (m.state !== 'taken_back') return 'sent';
        takenBack = true;
      } else break;
    }
    if (takenBack) return 'taken_back';
    const rows = selectChat(s, session)?.commandRows ?? {};
    return Object.keys(rows).some((c) => {
      const of = messageOfCommand(c);
      return of !== undefined && (of === base || of.startsWith(`${base}.`));
    })
      ? 'sent'
      : 'no';
  });
}

function SteerRow({ session, item }: { session: string; item: Item<'steer'> }) {
  const sendAgain = useChat((s) => s.sendAgain);
  // A steer discarded, or whose delivery is unknown, goes again only when
  // the owner asks; one not delivered the gateway sends as the next turn.
  const ownerDecides =
    steerNeedsOwner(item.status) && item.origin === 'owner' && item.text !== undefined;
  const again = useSentAgain(session, item.steer, ownerDecides);
  return (
    <UserBubble text={item.text} origin={item.origin} at={item.at}>
      <div
        className="chat-command-meta"
        role="status"
        data-tone={ownerDecides && again !== 'sent' ? 'warning' : undefined}
      >
        <span>
          Steer: {steerSentence(item.status, item.cause)}
          {again === 'sent' && ' Sent again as a new message.'}
          {again === 'taken_back' && ' Sent again as a new message, then taken back.'}
        </span>
        {ownerDecides && again !== 'sent' && (
          <button type="button" onClick={() => void sendAgain(session, item.steer)}>
            Send again
          </button>
        )}
      </div>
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
  // An ask already on its way to the gateway: the outbox's row below the
  // transcript says what became of it.
  const busy = useChat((s) => s.outbox.pending[askAgainId(session, op)] !== undefined);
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

/**
 * Above a long chat's first page: "Earlier" while there are turns before it,
 * and why not when they could not be read (docs/app.md section 4.5).
 */
function Earlier({ session }: { session: string }) {
  const earlier = useChat((s) => s.transcripts[session]?.earlier);
  const load = useChat((s) => s.earlier);
  if (!earlier || earlier.state === 'none') return null;
  if (earlier.state === 'loading') {
    return (
      <p className="chat-earlier" role="status">
        Reading earlier messages…
      </p>
    );
  }
  if (earlier.state === 'failed') {
    const r = earlier.refusal;
    // A page whose start the kernel no longer serves is gone for good.
    if (r.code === 'history_rotated') {
      return (
        <p className="chat-earlier" role="status">
          Earlier messages are no longer kept.
        </p>
      );
    }
    return (
      <p className="chat-earlier chat-earlier--error" role="status">
        Earlier messages could not be read: {describeRefusal(r).text}{' '}
        <button type="button" className="chat-earlier-button" onClick={() => void load(session)}>
          Try again
        </button>
      </p>
    );
  }
  return (
    <p className="chat-earlier">
      <button type="button" className="chat-earlier-button" onClick={() => void load(session)}>
        Earlier messages
      </button>
    </p>
  );
}

/**
 * The session's rows, then the owner's messages it does not show yet, kept
 * scrolled to the end while the reader is there. Rows put in front (an
 * earlier page) keep the reader's place.
 */
export function Transcript({ session, items }: { session: string; items: TranscriptItem[] }) {
  const ref = useRef<HTMLDivElement>(null);
  const atEnd = useRef(true);
  const shown = useRef<{ first?: string; height: number }>({ height: 0 });
  const unsent = useUnsentCount(session);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const first = items[0]?.key;
    if (atEnd.current) {
      el.scrollTop = el.scrollHeight;
    } else if (shown.current.first !== undefined && first !== shown.current.first) {
      // An earlier page went in front: stay on the rows being read.
      el.scrollTop += el.scrollHeight - shown.current.height;
    }
    shown.current = { first, height: el.scrollHeight };
  }, [items, unsent]);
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
      <Earlier session={session} />
      {items.length === 0 && unsent === 0 ? (
        <p className="chat-empty">Nothing in this chat yet.</p>
      ) : (
        items.map((item) => <TranscriptRow key={item.key} session={session} item={item} />)
      )}
      <OutboxRows session={session} />
    </div>
  );
}
