// A chat's last messages, from today's components/SavedSessionHistory.tsx. They
// come from the chat's own events, which the store follows while this is shown
// as it does for the chat's screen. Reading them changes nothing in the chat.

import { useEffect, useMemo, useState } from 'react';
import ReactMarkdown, { type Components } from 'react-markdown';
import { originText, streamText } from '../../data/chat/describe';
import type { ChatSession, TranscriptItem } from '../../data/chat/model';
import { useChat } from '../../data/chat/store';
import { asText } from '../chat/toolText';

const SHOWN = 3;
const MAX_CHARS = 12_000;
/** Moving through the list with the keys does not open every chat on the way. */
const SETTLE_MS = 150;
/** The stream does not say when it has sent a chat's past: with no message by then, none is expected. */
const LOADING_MS = 2000;

interface Message {
  key: string;
  turn: string;
  /** The assistant, or whom an input is from. */
  speaker: string;
  user: boolean;
  text: string;
}

/** The last messages of a transcript: what the assistant says in one turn, round its tools, is one. */
function lastMessages(items: TranscriptItem[]): Message[] {
  const out: Message[] = [];
  for (let i = items.length - 1; i >= 0; i--) {
    const item = items[i];
    if (item.kind === 'input' || item.kind === 'steer') {
      if (!item.text?.trim()) continue;
      const speaker = originText(item.origin) ?? 'You';
      out.unshift({ key: item.key, turn: item.turn, speaker, user: true, text: item.text });
    } else if (item.kind === 'content' && item.contentKind === 'assistant') {
      const text = item.body === undefined ? '' : asText(item.body);
      if (!text.trim()) continue;
      const next = out[0];
      if (next && !next.user && next.turn === item.turn) next.text = `${text}\n\n${next.text}`;
      else out.unshift({ key: item.key, turn: item.turn, speaker: 'Assistant', user: false, text });
    } else continue;
    if (out.length > SHOWN) return out.slice(1);
  }
  return out;
}

// A link or an image is only its text here: opening the chat is what the pane is for.
const components: Components = {
  a: ({ children }) => <span>{children}</span>,
  img: ({ alt }) => <span>{alt || 'Image'}</span>,
};

export function LastMessages({ chat }: { chat: ChatSession }) {
  const session = chat.view.session;
  const openChat = useChat((s) => s.openChat);
  useEffect(() => {
    let close: (() => void) | undefined;
    const timer = setTimeout(() => {
      close = openChat(session);
    }, SETTLE_MS);
    return () => {
      clearTimeout(timer);
      close?.();
    };
  }, [openChat, session]);
  const items = useChat((s) => s.transcripts[session]?.chats.sessions[session]?.items);
  const stopped = useChat((s) => {
    const stream = s.transcripts[session]?.stream;
    return stream ? streamText(stream) : null;
  });
  const messages = useMemo(() => lastMessages(items ?? []), [items]);
  const live = useChat((s) => s.transcripts[session]?.stream.state === 'live');
  const [waited, setWaited] = useState(false);
  useEffect(() => {
    if (!live) return;
    const timer = setTimeout(() => setWaited(true), LOADING_MS);
    return () => {
      clearTimeout(timer);
      setWaited(false);
    };
  }, [live]);
  // Known to have none only when nothing has ever happened in it. One that has
  // may hold none to show here: only tool calls, or text this reader may not read.
  const none = !chat.lastActivityAt
    ? 'No messages yet.'
    : waited
      ? 'No messages to show.'
      : 'Loading preview…';
  return (
    <>
      {stopped && <p role="status">{stopped}</p>}
      {messages.length === 0 && !stopped && <p role="status">{none}</p>}
      {messages.map((m) => (
        <article
          key={m.key}
          className={`session-preview-message session-preview-message--${m.user ? 'user' : 'assistant'}`}
        >
          <p className="session-preview-speaker">{m.speaker}</p>
          <ReactMarkdown skipHtml components={components}>
            {m.text.slice(0, MAX_CHARS)}
          </ReactMarkdown>
        </article>
      ))}
    </>
  );
}
