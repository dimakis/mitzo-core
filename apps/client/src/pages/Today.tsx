// Today, from today's pages/Today.tsx: what needs the owner and the latest
// chats. Its search, seats, pins and morning briefing are here once something
// answers them.

import { useMemo } from 'react';
import { Link } from 'react-router-dom';
import { Icon } from '../components/chat/Icon';
import { NeedsYouSummary } from '../components/needs-you/Summary';
import { ConnectionLine, Page } from '../components/Page';
import { inTurn } from '../components/SessionStatus';
import { relativeTime } from '../data/chat/describe';
import { lastWritten, recentChats } from '../data/chat/lists';
import { chatName } from '../data/chat/model';
import { useChat } from '../data/chat/store';
import '../styles/today.css';

export function Today() {
  const sessions = useChat((s) => s.sessions);
  const listed = useChat((s) => s.listed);
  const recent = useMemo(() => recentChats(sessions, 3), [sessions]);
  // Times, and the day, are as of this render; nothing ticks (FE-12).
  const now = Date.now();
  return (
    <Page
      className="today-page"
      eyebrow={new Date(now).toLocaleDateString(undefined, {
        weekday: 'long',
        month: 'long',
        day: 'numeric',
      })}
      title="Today"
      actions={
        <Link className="home-secondary" to="/new">
          New session <Icon name="plus" size={16} />
        </Link>
      }
    >
      <ConnectionLine />
      <NeedsYouSummary now={now} />
      <section className="today-section" aria-labelledby="recent-title">
        <div className="workspace-section-heading">
          <h2 id="recent-title">Recent sessions</h2>
          <Link to="/chats">All sessions</Link>
        </div>
        {recent.length === 0 && (
          <p className="workspace-muted" role={listed ? undefined : 'status'}>
            {listed ? 'Your conversations will appear here.' : 'Loading recent chats…'}
          </p>
        )}
        {recent.map((c) => (
          <Link
            className="workspace-record"
            key={c.view.session}
            to={`/chats/${encodeURIComponent(c.view.session)}`}
          >
            <span>
              <strong>{chatName(c)}</strong>
              <small>
                {[
                  inTurn(c) && 'Active',
                  lastWritten(c) > 0 && relativeTime(lastWritten(c), now),
                ]
                  .filter(Boolean)
                  .join(' · ')}
              </small>
            </span>
            <Icon name="forward" size={16} />
          </Link>
        ))}
      </section>
    </Page>
  );
}
