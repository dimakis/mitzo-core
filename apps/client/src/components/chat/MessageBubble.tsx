// A message's bubble, the owner's or the agent's, from today's
// components/MessageBubble.tsx: its date, its copy button, and a long reply
// folded behind "Show more". Read aloud, reactions, replies and links to files
// are not here: nothing in the kernel or the gateway answers them yet.

import { memo, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { originText } from '../../data/chat/describe';
import { CopyButton } from './CopyButton';
import { Markdown } from './Markdown';

const COLLAPSE_HEIGHT = 300;

/** The short date is always shown; the exact one is its title. `brief` leaves the year to that title. */
export function MessageTime({ at, user, brief }: { at: number; user?: boolean; brief?: boolean }) {
  if (!at) return null;
  const date = new Date(at);
  return (
    <time
      className={`msg-timestamp${user ? ' msg-timestamp--user' : ''}`}
      dateTime={date.toISOString()}
      title={date.toLocaleString(undefined, {
        weekday: 'long',
        day: 'numeric',
        month: 'long',
        year: 'numeric',
        hour: '2-digit',
        minute: '2-digit',
        second: '2-digit',
        timeZoneName: 'short',
      })}
    >
      {date.toLocaleString(undefined, {
        day: 'numeric',
        month: 'short',
        year: brief ? undefined : 'numeric',
        hour: '2-digit',
        minute: '2-digit',
      })}
    </time>
  );
}

export function UserBubble({
  text,
  origin,
  at,
  children,
}: {
  /** Absent when the reader may not read content. */
  text?: string;
  origin: string;
  at: number;
  /** What became of the message, under the bubble. */
  children?: ReactNode;
}) {
  const from = originText(origin);
  return (
    <div className="chat-user-request">
      <div className="msg-bubble-group msg-bubble-group--user">
        <div
          className={`msg-bubble msg-bubble--user${from ? ' msg-bubble--from' : ''}`}
          role="group"
          aria-label={from ?? 'Message from you'}
        >
          {from && <span className="msg-bubble-origin">{from}</span>}
          <div className="msg-bubble-content">{text ?? '(content not shown to this reader)'}</div>
          <div className="msg-bubble-footer msg-bubble-footer--user">
            <MessageTime at={at} user />
            {text !== undefined && (
              <div className="msg-bubble-footer-actions">
                <CopyButton text={text} className="msg-bubble-copy msg-bubble-copy--user" />
              </div>
            )}
          </div>
        </div>
      </div>
      {children}
    </div>
  );
}

export const AssistantBubble = memo(function AssistantBubble({
  text,
  at = 0,
  from = 'Mitzo',
  children,
}: {
  text?: string;
  /** Absent where the caller shows the time. */
  at?: number;
  /** Who wrote it, where more than one agent does. */
  from?: string;
  /** Between the text and its buttons. */
  children?: ReactNode;
}) {
  const content = useRef<HTMLDivElement>(null);
  const [long, setLong] = useState(false);
  const [folded, setFolded] = useState(true);
  // Before it is painted, so a long reply is never seen whole and then folded.
  useLayoutEffect(() => {
    const el = content.current;
    if (!el) return;
    const measure = () => setLong(el.scrollHeight > COLLAPSE_HEIGHT);
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    // Its height changes with the window's width.
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [text]);
  return (
    <div
      className={`msg-bubble msg-bubble--assistant${long && folded ? ' msg-bubble--collapsed' : ''}`}
      role="group"
      aria-label={`Message from ${from}`}
    >
      <div ref={content} className="msg-bubble-markdown">
        {text === undefined ? <p>(content not shown to this reader)</p> : <Markdown text={text} />}
      </div>
      {children}
      <div className="msg-bubble-footer">
        {long && (
          <button
            type="button"
            className="msg-bubble-collapse-toggle"
            aria-expanded={!folded}
            onClick={() => setFolded((f) => !f)}
          >
            {folded ? 'Show more' : 'Show less'}
          </button>
        )}
        <MessageTime at={at} />
        {text !== undefined && (
          <div className="msg-bubble-footer-actions">
            <CopyButton text={text} className="msg-bubble-copy" />
          </div>
        )}
      </div>
    </div>
  );
});
