// A session's line in a list, as today's components/SessionActivityStatus.tsx
// shows it: its state in the kernel's words, and the time its list shows.

import { chatStateText, needsOwner, relativeTime } from '../data/chat/describe';
import type { ChatSession } from '../data/chat/model';
import '../styles/chat-list.css';

export function activity(c: ChatSession): 'working' | 'waiting' | 'idle' {
  if (needsOwner(c)) return 'waiting';
  const t = c.view.turn?.state;
  if (c.view.state === 'open' && (t === 'running' || t === 'waiting' || t === 'cancelling')) {
    return 'working';
  }
  return 'idle';
}

export function SessionStatus({
  chat,
  now,
  at,
}: {
  chat: ChatSession;
  now: number;
  /** The time shown; nothing for 0, which is not known. */
  at: number;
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
      {at > 0 && <time dateTime={new Date(at).toISOString()}>{relativeTime(at, now)}</time>}
    </span>
  );
}
