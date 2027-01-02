// What a message replies to, above it and in the composer, from today's
// components/ReplyQuote.tsx. In a chat it is a button that goes to the quoted
// message, and "Back to reply" returns. The sent text holds the quote and not
// its place, so it is found by its words (data/chat/quote.ts).

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import { selectChat, useChat } from '../../data/chat/store';
import { excerpt, type Author, type Quote } from '../../data/chat/quote';
import { Icon } from './Icon';
import { saidIn } from './said';

interface Jump {
  /** Goes to the quoted message, from the quote that was pressed. */
  to(quote: Quote, from: HTMLElement): void;
  /** Goes back to that quote; absent when it has not been left. */
  back?: () => void;
  /** The quote at `from` is no longer on the page, so nothing goes back to it. */
  gone(from: HTMLElement): void;
  /** The last quote pressed is of a message that is not on the page. */
  missing: boolean;
}

/** How long it is said that a message is not loaded. */
const NOTICE_MS = 6_000;

const JumpContext = createContext<Jump | null>(null);

/** The message's place on the page, by its item's key. */
const placeOf = (key: string) => document.querySelector<HTMLElement>(`[data-message=${JSON.stringify(key)}]`);

const sameAuthor = (a: Author, b: Author) => JSON.stringify(a) === JSON.stringify(b);

/** Around a chat's transcript and composer: lets their quotes go to what they quote. */
export function QuoteJumps({
  session,
  children,
}: {
  /** Absent: a chat that is not open yet, with nothing to quote. */
  session: string | undefined;
  children: ReactNode;
}) {
  const [left, setLeft] = useState<{ from: HTMLElement; to: HTMLElement } | null>(null);
  /** The press that found no message: each is said for its own time. */
  const [missed, setMissed] = useState<object | null>(null);
  // Another chat's are its own.
  useEffect(
    () => () => {
      setLeft(null);
      setMissed(null);
    },
    [session],
  );
  useEffect(() => {
    if (!missed) return;
    const over = setTimeout(() => setMissed(null), NOTICE_MS);
    return () => clearTimeout(over);
  }, [missed]);
  useEffect(() => {
    left?.to.classList.add('chat-reply-target');
    return () => left?.to.classList.remove('chat-reply-target');
  }, [left]);

  const to = useCallback(
    (quote: Quote, from: HTMLElement) => {
      const items = (session && selectChat(useChat.getState(), session)?.items) || [];
      // The latest that says it, before the reply if it has been sent.
      const reply = from.closest<HTMLElement>('[data-message]')?.dataset.message;
      const end = items.findIndex((i) => i.key === reply);
      const before = items.slice(0, end < 0 ? undefined : end).reverse();
      const quoted = before.find((i) => {
        const said = saidIn(i);
        return said && sameAuthor(said.author, quote.author) && excerpt(said.text) === quote.text;
      });
      const place = quoted && placeOf(quoted.key);
      if (!place) {
        setMissed({});
        return;
      }
      setMissed(null);
      setLeft({ from, to: place });
      place.scrollIntoView({ block: 'center' });
      place.focus({ preventScroll: true });
    },
    [session],
  );
  const gone = useCallback(
    (from: HTMLElement) => setLeft((now) => (now?.from === from ? null : now)),
    [],
  );
  const jump = useMemo<Jump>(
    () => ({
      to,
      gone,
      missing: missed !== null,
      ...(left && {
        back: () => {
          setLeft(null);
          left.from.scrollIntoView({ block: 'center' });
          left.from.focus({ preventScroll: true });
        },
      }),
    }),
    [to, gone, missed, left],
  );
  return <JumpContext.Provider value={jump}>{children}</JumpContext.Provider>;
}

/** At the end of the transcript, while a quoted message is being read. */
export function BackToReply() {
  const jump = useContext(JumpContext);
  return (
    <>
      {jump?.missing && (
        <p className="chat-reply-notice" role="status">
          The original message is not loaded in this chat.
        </p>
      )}
      {jump?.back && (
        <button type="button" className="chat-reply-return" onClick={jump.back}>
          <Icon name="undo" size={16} />
          Back to reply
        </button>
      )}
    </>
  );
}

function nameOf(author: Author): string {
  if (author === 'owner') return 'You';
  return author === 'agent' ? 'Mitzo' : author.name;
}

export function ReplyQuote({ quote }: { quote: Quote }) {
  const jump = useContext(JumpContext);
  const button = useRef<HTMLButtonElement>(null);
  const gone = jump?.gone;
  useEffect(() => {
    const from = button.current;
    return () => {
      if (from) gone?.(from);
    };
  }, [gone]);
  const what = (
    <>
      <span className="chat-reply-author">{nameOf(quote.author)}</span>
      <span className="chat-reply-excerpt">{quote.text}</span>
    </>
  );
  if (!jump) return <div className="chat-reply-link">{what}</div>;
  return (
    <button
      ref={button}
      type="button"
      className="chat-reply-link"
      aria-label={`Replying to: ${quote.text.slice(0, 120)}`}
      onClick={(e) => jump.to(quote, e.currentTarget)}
    >
      {what}
    </button>
  );
}
