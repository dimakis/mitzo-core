// The chat list beside a chat, from today's components/SessionPanel.tsx: the
// same words and order as the list's own page, from the same store, with the
// chats that need the owner in a group of their own, first. Search, pins, the
// tree and a row's actions (rename, delete, details) are not here.

import { memo, useMemo, useRef, useState } from 'react';
import { Link, useMatch } from 'react-router-dom';
import { chatsIn, grouped } from '../../data/chat/lists';
import { chatName, type ChatSession } from '../../data/chat/model';
import { useChat } from '../../data/chat/store';
import { Icon } from '../chat/Icon';
import { useBrowsing } from '../chats/useBrowsing';
import { lastActive, useChatOrder } from '../chats/useChatOrder';
import { SessionStatus } from '../SessionStatus';

const ChatRow = memo(function ChatRow({
  chat,
  shown,
  now,
}: {
  chat: ChatSession;
  /** It is the chat beside the list. */
  shown: boolean;
  now: number;
}) {
  return (
    <div className={`session-panel-item${shown ? ' session-panel-item--active' : ''}`}>
      <Link
        to={`/chats/${encodeURIComponent(chat.view.session)}`}
        className="session-panel-select"
        aria-current={shown ? 'page' : undefined}
      >
        <span className="session-panel-item-text">
          <span className="session-panel-item-summary">{chatName(chat)}</span>
          <SessionStatus chat={chat} now={now} at={lastActive(chat)} />
        </span>
      </Link>
    </div>
  );
});

export function ChatPanel() {
  const shown = useMatch('/chats/:session')?.params.session;
  const sessions = useChat((s) => s.sessions);
  const listed = useChat((s) => s.listed);
  const [showClosed, setShowClosed] = useState(false);
  const chats = useMemo(() => chatsIn(sessions), [sessions]);
  const scroller = useRef<HTMLDivElement>(null);
  const groups = grouped(useChatOrder(chats, useBrowsing(scroller)).ordered);
  // Times are as of this render; nothing ticks (FE-12).
  const now = Date.now();
  const group = (title: string, chats: ChatSession[]) =>
    chats.length > 0 && (
      <section aria-label={title}>
        <h2 className="session-list-group-title">{title}</h2>
        {chats.map((c) => (
          <ChatRow key={c.view.session} chat={c} shown={c.view.session === shown} now={now} />
        ))}
      </section>
    );
  return (
    <section className="session-panel" aria-label="Conversations">
      <Link to="/new" className="session-panel-new">
        <Icon name="edit" size={16} />
        New Chat
      </Link>
      <div className="session-panel-list" ref={scroller}>
        {group('Needs you', groups.needsYou)}
        {group('Recent conversations', groups.others)}
        {groups.needsYou.length + groups.others.length === 0 && (
          <p className="session-panel-empty">{listed ? 'No open chats.' : 'Loading chats…'}</p>
        )}
        {showClosed
          ? group('Closed', groups.closed)
          : groups.closed.length > 0 && (
              <button
                type="button"
                className="session-panel-more"
                onClick={() => setShowClosed(true)}
              >
                Show closed ({groups.closed.length})
              </button>
            )}
      </div>
    </section>
  );
}
