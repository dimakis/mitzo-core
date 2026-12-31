// An open Inbox item, from the request in today's pages/NotificationsView.tsx:
// what it is, where it waits, and the commands that resolve it. An approval's
// whole request is in its chat, so it is reviewed there (ItemControls).

import { Link } from 'react-router-dom';
import type { NeedsYouItem } from '../../data/gateway';
import { itemSentence, kindTitle } from '../../data/needs-you/describe';
import { ItemControls, usePlace } from './Item';

const timestamp = (at: number) =>
  new Date(at).toLocaleString(undefined, {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });

export function Detail({ item }: { item: NeedsYouItem }) {
  const { name, to } = usePlace(item);
  const expires = item.kind === 'approval_waiting' ? item.detail.expires_at : undefined;
  return (
    <div className="inbox-detail">
      <div className="inbox-detail-meta">
        <span>{kindTitle(item.kind)}</span>
        <time dateTime={new Date(item.since).toISOString()}>{timestamp(item.since)}</time>
      </div>
      <h2>{itemSentence(item)}</h2>
      <p className="workspace-muted">{name}</p>
      {to && <Link to={to}>Open session</Link>}
      {typeof expires === 'number' && (
        <p className="workspace-muted">Expires {timestamp(expires)}</p>
      )}
      <ItemControls item={item} />
    </div>
  );
}
