// The chat list on a phone, as today's SessionList shows it. Chats that need
// the owner come first, then the others by when he last wrote; closed chats
// sit behind "Show closed" (docs/app.md section 4.4). A service's background
// runs are not chats: the Pipelines page lists them.

import { useMemo } from 'react';
import { Link } from 'react-router-dom';
import { Icon } from '../components/chat/Icon';
import { ConnectionLine, Page } from '../components/Page';
import { SessionGroups } from '../components/SessionGroups';
import { SessionRow } from '../components/SessionRow';
import { groupChats, lastWritten } from '../data/chat/lists';
import { useChat } from '../data/chat/store';

export function Chats() {
  const sessions = useChat((s) => s.sessions);
  const listed = useChat((s) => s.listed);
  const groups = useMemo(() => groupChats(sessions), [sessions]);
  // Times are as of this render; nothing ticks (FE-12).
  const now = Date.now();
  return (
    <Page
      title="Chats"
      list
      actions={
        <Link to="/new" className="header-action" aria-label="New chat">
          <Icon name="plus" />
        </Link>
      }
    >
      <ConnectionLine />
      <SessionGroups
        groups={groups}
        others={{ label: 'Chats', caption: 'Recent conversations' }}
        closedLabel="Closed chats"
        empty={listed ? 'No open chats.' : 'Loading chats…'}
        row={(c) => (
          <SessionRow
            key={c.view.session}
            chat={c}
            now={now}
            to={`/chats/${encodeURIComponent(c.view.session)}`}
            at={lastWritten(c)}
          />
        )}
      />
    </Page>
  );
}
