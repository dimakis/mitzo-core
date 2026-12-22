// Needs you (docs/app.md section 4.2): everything waiting on the owner, in
// two groups, blocking an agent first. Each source says when it could not be
// checked, and its items are then the last it gave. Each item names its
// chat, why it waits, for how long, and the commands that resolve it.

import { useEffect, useState } from 'react';
import { useSearchParams } from 'react-router-dom';
import { Item } from '../components/needs-you/Item';
import { MitzoBrand } from '../components/shell';
import { TabBar } from '../components/TabBar';
import { useChat } from '../data/chat/store';
import { sourceText } from '../data/needs-you/describe';
import { useNeedsYou } from '../data/needs-you/store';
import { describeRefusal } from '../data/refusals';
import '../styles/chat-shared.css';
import '../styles/chat-list.css';
import '../styles/needs-you.css';

export function NeedsYou() {
  const view = useNeedsYou((s) => s.view);
  const failure = useNeedsYou((s) => s.failure);
  const items = view?.items ?? [];
  const blocking = items.filter((i) => i.group === 'blocking');
  const decisions = items.filter((i) => i.group === 'decision');
  // A notification opens `?item=ID` (slice 14).
  const [params] = useSearchParams();
  const opened = params.get('item');
  // The list held may be from before the notification (the app was in the
  // background, or the stream is behind): opening an item reads the list
  // again, and only that read, or a later one, can say the item has gone.
  const refresh = useNeedsYou((s) => s.refresh);
  const readSeq = useNeedsYou((s) => s.readSeq);
  // The read that can answer for the opened item, tied to that item: a read
  // made for one item never answers for the next one opened.
  const [checkedFrom, setCheckedFrom] = useState<{ item: string; from: number } | null>(null);
  useEffect(() => {
    if (opened === null) return;
    setCheckedFrom({ item: opened, from: useNeedsYou.getState().nextReadSeq() });
    void refresh(useChat.getState().cursor);
  }, [opened, refresh]);
  const listed = opened !== null && items.some((i) => i.id === opened);
  const checked =
    checkedFrom !== null &&
    checkedFrom.item === opened &&
    readSeq >= checkedFrom.from &&
    !failure;
  const openedGone = opened !== null && !listed && checked;
  const openedChecking = opened !== null && !listed && !checked;
  // Times are as of this render; nothing ticks (FE-12).
  const now = Date.now();
  return (
    // The chat list's frame: full height inside the safe area, with its gutter.
    <div className="session-list-page workspace-page conversation-library">
      <header className="session-list-header">
        <div className="session-list-header-title">
          <MitzoBrand />
          <h1>Needs you</h1>
        </div>
      </header>
      <TabBar />
      <div className="session-list-scroll">
        {failure && (
          <p className="chat-status-message chat-status-message--error" role="alert">
            Couldn’t check the gateway: {describeRefusal(failure).text}{' '}
            {view
              ? 'Showing the last list.'
              : 'There is no list to show yet; it is read again when the connection moves on.'}
          </p>
        )}
        {view?.sources.map((s) => {
          const text = sourceText(s);
          return text ? (
            <p key={s.source} className="chat-status-message" role="status">
              {text}
            </p>
          ) : null;
        })}
        {openedGone && (
          <p className="chat-status-message" role="status">
            That item no longer needs you: it was answered or resolved.
          </p>
        )}
        {openedChecking && (
          <p className="chat-status-message" role="status">
            Checking that item…
          </p>
        )}
        {blocking.length > 0 && (
          <section aria-label="Blocking an agent">
            <p className="conversation-list-caption">Blocking an agent</p>
            <ul className="needs-you-list">
              {blocking.map((i) => (
                <Item key={i.id} item={i} now={now} opened={i.id === opened} />
              ))}
            </ul>
          </section>
        )}
        {decisions.length > 0 && (
          <section aria-label="Your decision, nothing blocked">
            <p className="conversation-list-caption">Your decision, nothing blocked</p>
            <ul className="needs-you-list">
              {decisions.map((i) => (
                <Item key={i.id} item={i} now={now} opened={i.id === opened} />
              ))}
            </ul>
          </section>
        )}
        {view && items.length === 0 && <p className="session-list-empty">Nothing needs you.</p>}
        {!view && !failure && <p className="session-list-empty">Checking…</p>}
      </div>
    </div>
  );
}
