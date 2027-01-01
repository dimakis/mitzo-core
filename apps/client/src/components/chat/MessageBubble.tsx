// A message's bubble, the owner's or the agent's, from today's
// components/MessageBubble.tsx: its date, its copy and menu buttons, what it
// replies to, and a long answer folded behind "Show more". Read aloud and links
// to files are not here: nothing in the kernel or the gateway answers them yet.

import { memo, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { originText } from '../../data/chat/describe';
import { splitQuote } from '../../data/chat/quote';
import { CopyButton } from './CopyButton';
import { Markdown } from './Markdown';
import { useMenuButton } from './MessageActions';
import { MessageTime } from './MessageTime';
import { ReplyQuote } from './ReplyQuote';

const COLLAPSE_HEIGHT = 300;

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
  const menu = useMenuButton();
  const { quote, text: words } =
    text === undefined || from ? { quote: undefined, text } : splitQuote(text);
  return (
    <div className="chat-user-request">
      {quote && <ReplyQuote quote={quote} />}
      <div className="msg-bubble-group msg-bubble-group--user">
        <div
          className={`msg-bubble msg-bubble--user${from ? ' msg-bubble--from' : ''}`}
          role="group"
          aria-label={from ?? 'Message from you'}
        >
          {from && <span className="msg-bubble-origin">{from}</span>}
          <div className="msg-bubble-content">{words ?? '(content not shown to this reader)'}</div>
          <div className="msg-bubble-footer msg-bubble-footer--user">
            <MessageTime at={at} user />
            {words !== undefined && (
              <div className="msg-bubble-footer-actions">
                <CopyButton text={words} className="msg-bubble-copy msg-bubble-copy--user" />
                {menu}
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
  at,
}: {
  text?: string;
  at: number;
}) {
  const menu = useMenuButton();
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
      aria-label="Message from Mitzo"
    >
      <div ref={content} className="msg-bubble-markdown">
        {text === undefined ? <p>(content not shown to this reader)</p> : <Markdown text={text} />}
      </div>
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
            {menu}
          </div>
        )}
      </div>
    </div>
  );
});
