// What needs the owner, on Today, from today's components/NeedsYouList.tsx: the
// Inbox's items as short rows that open to the Inbox's own controls.

import { useId, useState } from 'react';
import { Link } from 'react-router-dom';
import { relativeTime } from '../../data/chat/describe';
import type { NeedsYouItem } from '../../data/gateway';
import { itemSentence, kindTitle } from '../../data/needs-you/describe';
import { useNeedsYou } from '../../data/needs-you/store';
import { Icon } from '../chat/Icon';
import { Health } from './Health';
import { ItemControls, usePlace } from './Item';
import '../../styles/needs-you-summary.css';

const INITIAL_ROWS = 5;

function Row({
  item,
  now,
  open,
  onToggle,
}: {
  item: NeedsYouItem;
  now: number;
  open: boolean;
  onToggle: () => void;
}) {
  const id = useId();
  const { name, to } = usePlace(item);
  return (
    <li className="needs-you-row">
      <div className="needs-you-row-main">
        <button
          type="button"
          className="needs-you-toggle"
          aria-expanded={open}
          aria-controls={id}
          onClick={onToggle}
        >
          <span className="needs-you-text">
            <strong>{itemSentence(item)}</strong>
            <small>
              <span className="needs-you-place">{name}</span>
              {` · ${kindTitle(item.kind)} · ${relativeTime(item.since, now)}`}
            </small>
          </span>
          <span className="needs-you-chevron">
            <Icon name="down" size={16} />
          </span>
        </button>
        {to && (
          <Link className="needs-you-jump" to={to} aria-label={`Open chat: ${name}`}>
            <Icon name="forward" />
          </Link>
        )}
      </div>
      {open && (
        <div id={id} className="needs-you-detail">
          <ItemControls item={item} />
        </div>
      )}
    </li>
  );
}

export function NeedsYouSummary({ now }: { now: number }) {
  const items = useNeedsYou((s) => s.view?.items);
  const failed = useNeedsYou((s) => s.failure !== null);
  const [open, setOpen] = useState<string | null>(null);
  const [showAll, setShowAll] = useState(false);
  const more = (items?.length ?? 0) - INITIAL_ROWS;
  return (
    <section className="needs-you" aria-labelledby="needs-you-title">
      <div className="needs-you-heading">
        <h2 id="needs-you-title">Needs you</h2>
        {items && <span className="needs-you-count">{items.length}</span>}
        <Link className="workspace-text-link" to="/needs-you">
          Inbox
        </Link>
      </div>
      <Health />
      {!items && !failed && (
        <p className="workspace-muted" role="status">
          Checking your chats for requests…
        </p>
      )}
      {items?.length === 0 && (
        <p className="workspace-muted">Nothing is waiting for you in any chat.</p>
      )}
      {items && items.length > 0 && (
        <ul className="needs-you-rows">
          {(showAll ? items : items.slice(0, INITIAL_ROWS)).map((item) => (
            <Row
              key={item.id}
              item={item}
              now={now}
              open={open === item.id}
              onToggle={() => setOpen((id) => (id === item.id ? null : item.id))}
            />
          ))}
        </ul>
      )}
      {more > 0 && (
        <button
          type="button"
          className="home-secondary needs-you-more"
          aria-expanded={showAll}
          onClick={() => setShowAll((all) => !all)}
        >
          {showAll ? 'Show fewer' : `Show ${more} more`}
        </button>
      )}
    </section>
  );
}
