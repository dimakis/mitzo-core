// The chat list on a phone, as today's SessionList shows it. Chats that need
// the owner come first, then the others by when he last wrote; closed chats
// sit behind "Show closed" (docs/app.md section 4.4). Each row's state is the
// kernel's, in words.

import { memo, useMemo, useState } from 'react';
import { Link } from 'react-router-dom';
import { Icon } from '../components/chat/Icon';
import { MitzoBrand } from '../components/shell';
import { TabBar } from '../components/TabBar';
import { chatStateText, needsOwner, relativeTime, streamText } from '../data/chat/describe';
import { chatName, type ChatSession } from '../data/chat/model';
import { useChat } from '../data/chat/store';
import { describeRefusal } from '../data/refusals';
import { useSession } from '../data/store';
import '../styles/chat-shared.css';
import '../styles/chat-list.css';

function activity(c: ChatSession): 'working' | 'waiting' | 'idle' {
  if (needsOwner(c)) return 'waiting';
  const t = c.view.turn?.state;
  if (c.view.state === 'open' && (t === 'running' || t === 'waiting' || t === 'cancelling')) {
    return 'working';
  }
  return 'idle';
}

const SessionRow = memo(function SessionRow({ chat, now }: { chat: ChatSession; now: number }) {
  const name = chatName(chat);
  const state = activity(chat);
  return (
    <Link
      to={`/chats/${encodeURIComponent(chat.view.session)}`}
      className="session-item"
      data-activity={state}
      aria-label={`Open ${name}`}
    >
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
          {/* When the owner last wrote, or else its latest event seen; nothing if neither is known. */}
          {activeAt(chat) > 0 && (
            <time dateTime={new Date(activeAt(chat)).toISOString()}>
              {relativeTime(activeAt(chat), now)}
            </time>
          )}
        </span>
      </div>
    </Link>
  );
});

const ENDED = new Set(['closed', 'abandoned']);

/** When the owner last wrote to a chat, else its latest event this device saw; 0 if neither. */
function activeAt(c: ChatSession): number {
  return c.lastOwnerInputAt || c.lastAt;
}

/** The list's groups, in order (section 4.4). */
export function groupChats(sessions: Record<string, ChatSession>) {
  const all = Object.values(sessions);
  // By when the owner last wrote, then the newest session first.
  const byOwnerInput = (a: ChatSession, b: ChatSession) =>
    b.lastOwnerInputAt - a.lastOwnerInputAt || Number(b.view.session) - Number(a.view.session);
  const live = all.filter((c) => !ENDED.has(c.view.state));
  return {
    needsYou: live.filter(needsOwner).sort(byOwnerInput),
    others: live.filter((c) => !needsOwner(c)).sort(byOwnerInput),
    closed: all.filter((c) => ENDED.has(c.view.state)).sort(byOwnerInput),
  };
}

export function Chats() {
  const sessions = useChat((s) => s.sessions);
  const listed = useChat((s) => s.listed);
  const stream = useChat((s) => s.stream);
  const auth = useSession((s) => s.auth);
  const kernel = useSession((s) => s.kernel);
  const signOut = useSession((s) => s.signOut);
  const signOutRefusal = useSession((s) => s.signOutRefusal);
  const [showClosed, setShowClosed] = useState(false);
  const groups = useMemo(() => groupChats(sessions), [sessions]);
  // Times are as of this render; nothing ticks (FE-12).
  const now = Date.now();
  const streamLine = streamText(stream);
  const kernelLine =
    kernel && kernel.state === 'unreachable'
      ? describeRefusal({ source: 'gateway', code: kernel.code }).text
      : null;
  const empty = groups.needsYou.length + groups.others.length === 0;

  return (
    <div className="session-list-page workspace-page conversation-library">
      <header className="session-list-header">
        <div className="session-list-header-title">
          <MitzoBrand />
          <h1>Chats</h1>
        </div>
        <div className="conversation-header-actions">
          <Link to="/new" className="header-action" aria-label="New chat">
            <Icon name="plus" />
          </Link>
          <details className="conversation-options">
            <summary aria-label="Options" className="header-action">
              <Icon name="more" />
            </summary>
            <div className="conversation-options-menu">
              {auth.state === 'signed_in' && (
                <p>
                  Signed in as {auth.device} until {new Date(auth.expiresAt).toLocaleString()}.
                </p>
              )}
              <Link to="/accounts">Accounts and usage</Link>
              <Link to="/devices">Devices</Link>
              <button type="button" onClick={() => void signOut()}>
                Sign out
              </button>
            </div>
          </details>
        </div>
      </header>
      <TabBar />
      <div className="session-list-scroll">
        {signOutRefusal && (
          <p className="chat-status-message chat-status-message--error" role="alert">
            {describeRefusal(signOutRefusal).text} {describeRefusal(signOutRefusal).next}
          </p>
        )}
        {(streamLine || kernelLine) && (
          <p className="chat-status-message" role="status">
            {streamLine ?? kernelLine}
          </p>
        )}
        {groups.needsYou.length > 0 && (
          <section aria-label="Needs you">
            <p className="conversation-list-caption">Needs you</p>
            <div className="session-list">
              {groups.needsYou.map((c) => (
                <SessionRow key={c.view.session} chat={c} now={now} />
              ))}
            </div>
          </section>
        )}
        {groups.others.length > 0 && (
          <section aria-label="Chats">
            <p className="conversation-list-caption">Recent conversations</p>
            <div className="session-list">
              {groups.others.map((c) => (
                <SessionRow key={c.view.session} chat={c} now={now} />
              ))}
            </div>
          </section>
        )}
        {empty && (
          <p className="session-list-empty">
            {listed ? 'No open chats.' : 'Loading chats…'}
          </p>
        )}
        {groups.closed.length > 0 &&
          (showClosed ? (
            <section aria-label="Closed chats">
              <p className="conversation-list-caption">Closed</p>
              <div className="session-list">
                {groups.closed.map((c) => (
                  <SessionRow key={c.view.session} chat={c} now={now} />
                ))}
              </div>
            </section>
          ) : (
            <button type="button" className="session-show-closed" onClick={() => setShowClosed(true)}>
              Show closed ({groups.closed.length})
            </button>
          ))}
      </div>
    </div>
  );
}
