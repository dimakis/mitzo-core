// The chat list, from today's pages/SessionList.tsx: search, filters, and the
// chats by when each last did something, with one shown beside the list in a
// wide window (docs/app.md section 4.4). Closed chats sit behind "Show closed".
// A service's background runs are not chats: the Pipelines page lists them.

import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Link, useLocation, useNavigate } from 'react-router-dom';
import { Icon } from '../components/chat/Icon';
import { ChatMenu } from '../components/chats/ChatActions';
import { ChatDetails, ChatPeek } from '../components/chats/ChatDialogs';
import { ChatRow, type ActionsAt } from '../components/chats/ChatRow';
import { ChatPane } from '../components/chats/lazy';
import { MovingList } from '../components/chats/MovingList';
import { useBrowsing } from '../components/chats/useBrowsing';
import { useChatOrder } from '../components/chats/useChatOrder';
import { useDesktop } from '../components/desktop/useDesktop';
import { ConnectionLine, Page } from '../components/Page';
import { inTurn } from '../components/SessionStatus';
import { needsOwner } from '../data/chat/describe';
import { groupChats } from '../data/chat/lists';
import { chatName, type ChatSession } from '../data/chat/model';
import { useChat } from '../data/chat/store';
import '../styles/chats.css';

const active = (c: ChatSession) =>
  inTurn(c) || c.view.state === 'opening' || c.view.state === 'stopping';

const FILTERS = {
  all: { label: 'All', caption: 'Recent conversations', empty: 'Start your first conversation' },
  active: { label: 'Active', caption: 'In progress', empty: 'No active conversations' },
  attention: {
    label: 'Needs you',
    caption: 'Waiting for you',
    empty: 'Nothing needs you right now',
  },
} as const;
type Filter = keyof typeof FILTERS;

/** Which of the page's parts is over the list, and for which chat. */
type Over =
  | { kind: 'menu'; session: string; at: ActionsAt }
  | { kind: 'peek' | 'details'; session: string };

export function Chats() {
  const sessions = useChat((s) => s.sessions);
  const listed = useChat((s) => s.listed);
  const wide = useDesktop();
  const navigate = useNavigate();
  const [filter, setFilter] = useState<Filter>('all');
  const [showClosed, setShowClosed] = useState(false);
  const [search, setSearch] = useState('');
  const [previewed, setPreviewed] = useState<string>();
  const [over, setOver] = useState<Over>();
  const close = useCallback(() => setOver(undefined), []);

  const groups = useMemo(() => groupChats(sessions), [sessions]);
  const chats = useMemo(
    () => [...groups.needsYou, ...groups.others, ...groups.closed],
    [groups],
  );
  const scroller = useRef<HTMLDivElement>(null);
  const browsing = useBrowsing(scroller);
  const query = search.trim().toLowerCase();
  const held = browsing || over !== undefined || query !== '';
  const { ordered, updated, showLatest } = useChatOrder(chats, held);

  const closed = new Set(groups.closed);
  const lists = {
    all: showClosed ? ordered : ordered.filter((c) => !closed.has(c)),
    active: ordered.filter(active),
    attention: ordered.filter(needsOwner),
  };
  const visible = query
    ? ordered.filter((c) => chatName(c).toLowerCase().includes(query))
    : lists[filter];
  const { caption, empty } = FILTERS[filter];

  // The first is shown until one is chosen, as in today's.
  const shown = wide ? (previewed && sessions[previewed]) || visible[0] : undefined;
  const chatOver = over && sessions[over.session];

  const open = (session: string) => navigate(`/chats/${encodeURIComponent(session)}`);
  const onActions = useCallback(
    (session: string, at: ActionsAt) => {
      if (wide) setPreviewed(session);
      setOver(wide ? { kind: 'menu', session, at } : { kind: 'peek', session });
    },
    [wide],
  );

  // The masthead's search leads here, from any page.
  const field = useRef<HTMLInputElement>(null);
  const { hash, key } = useLocation();
  useEffect(() => {
    if (hash === '#conversation-search') field.current?.focus();
  }, [hash, key]);

  // Times are as of this render; nothing ticks (FE-12).
  const now = Date.now();
  const rows = visible.map((c) => (
    <ChatRow
      key={c.view.session}
      chat={c}
      now={now}
      wide={wide}
      selected={c === shown}
      onPreview={setPreviewed}
      onActions={onActions}
    />
  ));

  return (
    <Page
      title="Chats"
      list
      className="conversation-library"
      actions={
        <Link to="/new" className="header-action" aria-label="New chat">
          <Icon name="edit" />
          <span className="conversation-new-label">New chat</span>
        </Link>
      }
    >
      <div className="session-list-scroll" ref={scroller}>
        <ConnectionLine />
        <div className="conversation-search">
          <input
            id="conversation-search"
            ref={field}
            type="search"
            aria-label="Search conversations"
            placeholder="Search conversations…"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
          {query && (
            <button type="button" onClick={() => setSearch('')}>
              Clear search
            </button>
          )}
        </div>
        {query ? (
          <p className="conversation-list-caption" role="status">
            {rows.length} {rows.length === 1 ? 'result' : 'results'}
          </p>
        ) : (
          <>
            <div className="conversation-filters" role="group" aria-label="Conversation filters">
              {(Object.keys(FILTERS) as Filter[]).map((f) => (
                <button key={f} type="button" aria-pressed={f === filter} onClick={() => setFilter(f)}>
                  {FILTERS[f].label} {f !== 'all' && <span>{lists[f].length}</span>}
                </button>
              ))}
              {closed.size > 0 && (
                <button
                  type="button"
                  aria-pressed={showClosed}
                  onClick={() => {
                    setShowClosed(!showClosed);
                    setFilter('all');
                  }}
                >
                  Show closed <span>{closed.size}</span>
                </button>
              )}
            </div>
            <p className="conversation-list-caption">
              {caption}
              {updated > 0 && !over && (
                <button
                  type="button"
                  className="session-freshness"
                  onClick={() => {
                    showLatest();
                    scroller.current?.scrollTo?.({ top: 0 });
                  }}
                >
                  {updated} updated · show latest ↑
                </button>
              )}
            </p>
          </>
        )}
        {rows.length === 0 && (
          <p className="session-list-empty">
            {!listed
              ? 'Loading…'
              : query
                ? 'No matching conversations'
                : filter === 'all' && closed.size > 0
                  ? 'No open conversations'
                  : empty}
          </p>
        )}
        <MovingList>{rows}</MovingList>
      </div>
      {shown && <ChatPane chat={shown} now={now} onActions={onActions} />}
      {over && chatOver && over.kind === 'menu' && (
        <ChatMenu
          session={over.session}
          at={over.at}
          onClose={close}
          onOpen={() => open(over.session)}
          onDetails={() => setOver({ kind: 'details', session: over.session })}
        />
      )}
      {over && chatOver && over.kind === 'peek' && (
        <ChatPeek chat={chatOver} now={now} onClose={close} onOpen={() => open(over.session)} />
      )}
      {over && chatOver && over.kind === 'details' && (
        <ChatDetails chat={chatOver} onClose={close} />
      )}
    </Page>
  );
}
