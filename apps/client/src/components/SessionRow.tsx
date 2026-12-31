// One session in a list, as today's SessionList shows it: its name, its state
// in the kernel's words and a time. The Pipelines page says where a row leads,
// which time it shows and what else it says; the chat list has its own row, with
// actions (chats/ChatRow.tsx).

import { memo } from 'react';
import { Link } from 'react-router-dom';
import { chatName, type ChatSession } from '../data/chat/model';
import { activity, SessionStatus } from './SessionStatus';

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
        <SessionStatus chat={chat} now={now} at={at} />
        {detail && <div className="session-item-detail">{detail}</div>}
      </div>
    </Link>
  );
});
