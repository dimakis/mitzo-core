// A chat's line in a list, as today's components/SessionActivityStatus.tsx
// shows it: its state in the kernel's words, and when it was last active.

import { chatStateText, needsOwner, relativeTime } from '../data/chat/describe';
import type { ChatSession } from '../data/chat/model';

export function activity(c: ChatSession): 'working' | 'waiting' | 'idle' {
  if (needsOwner(c)) return 'waiting';
  const t = c.view.turn?.state;
  if (c.view.state === 'open' && (t === 'running' || t === 'waiting' || t === 'cancelling')) {
    return 'working';
  }
  return 'idle';
}

/** When the owner last wrote to a chat, else its latest event this device saw; 0 if neither. */
function activeAt(c: ChatSession): number {
  return c.lastOwnerInputAt || c.lastAt;
}

export function SessionStatus({ chat, now }: { chat: ChatSession; now: number }) {
  const state = activity(chat);
  const at = activeAt(chat);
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
      {/* When the owner last wrote, or else its latest event seen; nothing if neither is known. */}
      {at > 0 && <time dateTime={new Date(at).toISOString()}>{relativeTime(at, now)}</time>}
    </span>
  );
}
