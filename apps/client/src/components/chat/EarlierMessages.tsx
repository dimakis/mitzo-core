// Above a long chat's first page (docs/app.md section 4.5), from today's
// components/EarlierMessages.tsx: scrolling up to it reads the page before, and
// its button does the same by hand. A page that could not be read stays, says
// why, and waits for the owner.

import { useChat } from '../../data/chat/store';
import { describeRefusal } from '../../data/refusals';
import { Icon } from './Icon';

/** How far from the top a page is read, in px, so it is there on arrival. */
const AHEAD = 400;

/**
 * Called as the reader scrolls up. Only a scroll reads a page: a chat that
 * opens, or a page put in front, has its top near without anyone asking.
 */
export function readEarlierNear(session: string, top: number) {
  const { transcripts, earlier } = useChat.getState();
  if (top < AHEAD && transcripts[session]?.earlier.state === 'more') void earlier(session);
}

export function EarlierMessages({ session }: { session: string }) {
  const earlier = useChat((s) => s.transcripts[session]?.earlier);
  const load = useChat((s) => s.earlier);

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
    <div className="chat-history-earlier">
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
