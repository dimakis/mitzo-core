// The Inbox (Needs you, docs/app.md section 4.2), from today's
// pages/UnifiedInboxView.tsx: everything waiting on the owner, blocking an
// agent first, and the one that is open with the commands that resolve it. On a
// phone the open item takes the list's place; a wide window has both. Each
// source says when it could not be checked, and its items are then the last it
// gave. Today's other views, its archive and its read marks are not here: the
// gateway keeps only what waits now.

import { useEffect, useMemo, useRef, useState } from 'react';
import { useLocation, useNavigate, useSearchParams } from 'react-router-dom';
import { useShallow } from 'zustand/react/shallow';
import { Icon } from '../components/chat/Icon';
import { useDesktop } from '../components/desktop/useDesktop';
import { Detail } from '../components/needs-you/Detail';
import { Filters, GROUPS, narrow, type Placed } from '../components/needs-you/Filters';
import { Health } from '../components/needs-you/Health';
import { placeOf } from '../components/needs-you/Item';
import { Page } from '../components/Page';
import { useChat } from '../data/chat/store';
import type { NeedsYouItem } from '../data/gateway';
import { itemSentence, kindTitle } from '../data/needs-you/describe';
import { useNeedsYou } from '../data/needs-you/store';
import '../styles/inbox.css';

const NONE: NeedsYouItem[] = [];

/** On the history entry of an item opened from the list, the entry before it. */
const FROM_LIST = { fromList: true };

function Row({
  item,
  place,
  opened,
  onOpen,
}: Placed & { opened: boolean; onOpen: () => void }) {
  const title = itemSentence(item);
  return (
    <li>
      <button
        type="button"
        className="inbox-record"
        id={item.id}
        aria-label={`${title} ${place}`}
        aria-current={opened ? 'true' : undefined}
        onClick={onOpen}
      >
        <span className="inbox-record-meta">
          <small>{kindTitle(item.kind)}</small>
          <time dateTime={new Date(item.since).toISOString()}>
            {new Date(item.since).toLocaleDateString(undefined, { month: 'short', day: 'numeric' })}
          </time>
        </span>
        <strong>{title}</strong>
        <span className="inbox-record-place">{place}</span>
        <span className="inbox-record-footer">
          <small>{GROUPS[item.group]}</small>
          <span className="inbox-record-open">
            {item.kind === 'approval_waiting' ? 'Review request' : 'Open'}{' '}
            <Icon name="forward" size={16} />
          </span>
        </span>
      </button>
    </li>
  );
}

/** In place of the list's items or of the open one, when there is none to show. */
function Empty({ title, children }: { title: string; children: string }) {
  return (
    <div className="inbox-empty">
      <Icon name="check" />
      <h2>{title}</h2>
      <p className="workspace-muted">{children}</p>
    </div>
  );
}

function Placeholder({ title, children }: { title: string; children?: string }) {
  return (
    <div className="inbox-placeholder">
      <h2>{title}</h2>
      {children && <p>{children}</p>}
    </div>
  );
}

export function NeedsYou() {
  const desktop = useDesktop();
  const view = useNeedsYou((s) => s.view);
  const failure = useNeedsYou((s) => s.failure);
  const items = view?.items ?? NONE;
  const names = useChat(useShallow((s) => items.map((i) => placeOf(i, s.sessions).name)));
  const all = useMemo(() => {
    const placed = items.map((item, i) => ({ item, place: names[i] }));
    const group = (g: NeedsYouItem['group']) => placed.filter(({ item }) => item.group === g);
    return [...group('blocking'), ...group('decision')];
  }, [items, names]);

  // `?item=ID` is the open item: a row opens it, and so does a notification
  // (slice 14). The rest of the address is the search and the filters.
  const [params, setParams] = useSearchParams();
  const opened = params.get('item');
  const location = useLocation();
  const navigate = useNavigate();
  const change = (
    key: string,
    value: string | null,
    options: { replace: boolean; state?: unknown } = { replace: true },
  ) =>
    setParams((old) => {
      const next = new URLSearchParams(old);
      if (value) next.set(key, value);
      else next.delete(key);
      return next;
    }, options);

  // The list held may be from before the notification (the app was in the
  // background, or the stream is behind): opening an item it lacks reads the
  // list again, and only that read, or a later one, can say the item has gone.
  // An item it has needs no read of its own: the first later list without it
  // says so.
  const refresh = useNeedsYou((s) => s.refresh);
  const readSeq = useNeedsYou((s) => s.readSeq);
  // The read that can answer for the opened item, tied to that item: a read
  // made for one item never answers for the next one opened.
  const [checkedFrom, setCheckedFrom] = useState<{ item: string; from: number } | null>(null);
  useEffect(() => {
    if (opened === null) return;
    const held = useNeedsYou.getState();
    if (held.view?.items.some((i) => i.id === opened)) {
      setCheckedFrom({ item: opened, from: held.readSeq + 1 });
      return;
    }
    setCheckedFrom({ item: opened, from: held.nextReadSeq() });
    void refresh(useChat.getState().cursor);
  }, [opened, refresh]);
  const open = all.find(({ item }) => item.id === opened)?.item;
  const checked =
    checkedFrom !== null &&
    checkedFrom.item === opened &&
    readSeq >= checkedFrom.from &&
    !failure;

  // On a phone the open item takes the list's place: the way back is focused,
  // and going back returns to the row, where the list was.
  const hideList = !desktop && opened !== null;
  const back = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const left = useRef<{ row: string; list: number; page: number } | null>(null);
  const page = () => list.current?.closest('.workspace-page');
  const show = (id: string) => {
    left.current = {
      row: id,
      list: list.current?.scrollTop ?? 0,
      page: page()?.scrollTop ?? 0,
    };
    // One history entry for the open item, whichever it is: the list is the
    // entry before it, and the open item's entry says so.
    change(
      'item',
      id,
      opened === null
        ? { replace: false, state: FROM_LIST }
        : { replace: true, state: location.state },
    );
  };
  // Back to the list's own entry, so that none is left behind. Where the entry
  // before is not this list, the open item's entry becomes the list: an item
  // opened by its address, or one whose filters changed beside it.
  const close = () => {
    if (location.state?.fromList === true) void navigate(-1);
    else change('item', null);
  };
  useEffect(() => {
    if (opened !== null) {
      back.current?.focus();
      return;
    }
    const was = left.current;
    left.current = null;
    if (!was || !list.current) return;
    list.current.scrollTop = was.list;
    const top = page();
    if (top) top.scrollTop = was.page;
    document.getElementById(was.row)?.focus({ preventScroll: true });
  }, [opened]);
  // In a wide window, a notification's item is brought into the list's view.
  const listed = open !== undefined;
  useEffect(() => {
    if (opened !== null && listed) document.getElementById(opened)?.scrollIntoView?.({ block: 'nearest' });
  }, [opened, listed]);

  // Times are as of this render; nothing ticks (FE-12).
  const shown = narrow(all, params, Date.now());
  // Only a read that answered, of sources that could all be checked, can say
  // that nothing waits.
  const sound = view !== null && !failure && view.sources.every((s) => s.health === 'ok');

  return (
    <Page
      title="Inbox"
      description="Everything waiting on you, in one place."
      count={items.length}
      list
      className="inbox-page"
    >
      <Health retry />
      {hideList ? (
        <button ref={back} type="button" className="inbox-back" onClick={close}>
          <Icon name="back" size={16} /> Back to Inbox
        </button>
      ) : (
        <Filters all={all} params={params} change={change} />
      )}
      <div className="inbox-panels">
        {!hideList && (
          <div className="inbox-scroll" ref={list}>
            {view ? (
              <p className="inbox-total workspace-muted">
                {shown.length < all.length
                  ? `${shown.length} of ${all.length} items`
                  : `${all.length} ${all.length === 1 ? 'item' : 'items'}`}
              </p>
            ) : (
              !failure && <p role="status">Loading Inbox…</p>
            )}
            {shown.length > 0 && (
              <ul className="inbox-records">
                {shown.map(({ item, place }) => (
                  <Row
                    key={item.id}
                    item={item}
                    place={place}
                    opened={item.id === opened}
                    onOpen={() => show(item.id)}
                  />
                ))}
              </ul>
            )}
            {view &&
              shown.length === 0 &&
              (all.length > 0 ? (
                <Empty title="No matches">Try another search or adjust your filters.</Empty>
              ) : sound ? (
                <Empty title="You’re all caught up">Nothing is waiting on you.</Empty>
              ) : (
                <p className="session-list-empty">
                  Nothing was waiting when the Inbox was last checked.
                </p>
              ))}
          </div>
        )}
        {(desktop || hideList) && (
          <section className="inbox-inspector" aria-label="Inbox details">
            {open ? (
              <Detail key={open.id} item={open} />
            ) : opened === null ? (
              <Placeholder title="Select an item">
                Read the context and choose what comes next.
              </Placeholder>
            ) : checked ? (
              <Placeholder title="That item no longer needs you">
                It was answered or resolved.
              </Placeholder>
            ) : (
              <Placeholder title="Checking that item…" />
            )}
          </section>
        )}
      </div>
    </Page>
  );
}
