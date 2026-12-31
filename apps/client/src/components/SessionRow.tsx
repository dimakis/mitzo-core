// One session in a list, as today's SessionList shows it: its name, its state
// in the kernel's words and a time. The chat list and the Pipelines tab share
// it; each says where a row leads, which time it shows and what else it says.

import { memo } from 'react';
import { Link } from 'react-router-dom';
import { chatStateText, needsOwner, relativeTime } from '../data/chat/describe';
import { chatName, type ChatSession } from '../data/chat/model';

function activity(c: ChatSession): 'working' | 'waiting' | 'idle' {
  if (needsOwner(c)) return 'waiting';
  const t = c.view.turn?.state;
  if (c.view.state === 'open' && (t === 'running' || t === 'waiting' || t === 'cancelling')) {
    return 'working';
  }
  return 'idle';
}

export const SessionRow = memo(function SessionRow({
  chat,
  now,
  to,
  at,
  detail,
}: {
  chat: ChatSession;
  now: number;
  to: string;
  /** The time shown; nothing for 0, which is not known. */
  at: number;
  /** A second line. */
  detail?: string;
}) {
  const name = chatName(chat);
  const state = activity(chat);
  return (
    <Link to={to} className="session-item" data-activity={state} aria-label={`Open ${name}`}>
      {state === 'working' && (
        <span className="session-status-dot" role="status" aria-label="Session active" />
      )}
      <div className="session-item-content">
        <div className="session-item-summary">{name}</div>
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
        {detail && <div className="session-item-detail">{detail}</div>}
      </div>
    </Link>
  );
});
