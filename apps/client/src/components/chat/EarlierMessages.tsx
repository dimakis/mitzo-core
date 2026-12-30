// Above a long chat's first page (docs/app.md section 4.5), from today's
// components/EarlierMessages.tsx: reaching it reads the page before, and its
// button does the same by hand. A page that could not be read stays, says why,
// and waits for the owner.

import { useEffect, useRef, type RefObject } from 'react';
import { useChat } from '../../data/chat/store';
import { describeRefusal } from '../../data/refusals';
import { Icon } from './Icon';

/** How far above the visible rows a page is read, so it is there on arrival. */
const AHEAD = '400px 0px 0px 0px';

export function EarlierMessages({
  session,
  scroller,
}: {
  session: string;
  scroller: RefObject<HTMLElement | null>;
}) {
  const earlier = useChat((s) => s.transcripts[session]?.earlier);
  const load = useChat((s) => s.earlier);
  const row = useRef<HTMLDivElement>(null);
  const available = earlier?.state === 'more';
  useEffect(() => {
    const el = row.current;
    if (!el || !available || typeof IntersectionObserver === 'undefined') return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) void load(session);
      },
      { root: scroller.current, rootMargin: AHEAD },
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, [available, load, scroller, session]);

  if (!earlier || earlier.state === 'none') return null;
  const loading = earlier.state === 'loading';
  const refusal = earlier.state === 'failed' ? earlier.refusal : undefined;
  // A page whose start the kernel no longer serves is gone for good.
  if (refusal?.code === 'history_rotated') {
    return (
      <p className="chat-status-message" role="status">
        Earlier messages are no longer kept.
      </p>
    );
  }
  return (
    <div ref={row} className="chat-history-earlier">
      <button
        type="button"
        className="chat-history-earlier-action"
        disabled={loading}
        aria-busy={loading}
        onClick={() => void load(session)}
      >
        <Icon name={refusal ? 'retry' : loading ? 'loading' : 'up'} size={16} />
        <span>
          {loading
            ? 'Loading earlier messages…'
            : refusal
              ? 'Retry earlier messages'
              : 'Show earlier messages'}
        </span>
      </button>
      {refusal && (
        <p className="chat-history-earlier-error" role="alert">
          Earlier messages could not be read: {describeRefusal(refusal).text}
        </p>
      )}
    </div>
  );
}
