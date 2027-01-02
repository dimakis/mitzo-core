// A session's line in a list, as today's components/SessionActivityStatus.tsx
// shows it: its state in the kernel's words, and the time its list shows.

import { chatStateText, needsOwner, relativeTime } from '../data/chat/describe';
import type { ChatSession } from '../data/chat/model';
import '../styles/chat-list.css';

/** Whether a turn is under way, even one that waits on the owner. */
export function inTurn(c: ChatSession): boolean {
  const t = c.view.turn?.state;
  return c.view.state === 'open' && (t === 'running' || t === 'waiting' || t === 'cancelling');
}

export function activity(c: ChatSession): 'working' | 'waiting' | 'idle' {
  if (needsOwner(c)) return 'waiting';
  return inTurn(c) ? 'working' : 'idle';
}

export function SessionStatus({
  chat,
  now,
  at,
  label,
}: {
  chat: ChatSession;
  now: number;
  /** The time shown; nothing for 0, which is not known. */
  at: number;
  /** What happened then. */
  label?: string;
}) {
  const state = activity(chat);
  return (
    <span className="session-activity-status" data-state={state}>
      <span className="session-activity-label">
        {state === 'working' && (
          <span className="session-activity-bars" aria-hidden="true">
            <i />
            <i />
            <i />
          </span>
        )}
        {chatStateText(chat)}
      </span>
      {at > 0 && (
        <time dateTime={new Date(at).toISOString()}>
          {label && `${label} `}
          {relativeTime(at, now)}
        </time>
      )}
    </span>
  );
}
