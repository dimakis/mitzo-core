// A page's sessions in groups: those that need the owner, the others, and the
// ended ones behind "Show closed" (docs/app.md section 4.4). The chat list and
// the Pipelines page share it; each draws its own rows.

import { useState, type ReactNode } from 'react';
import type { Groups } from '../data/chat/lists';
import type { ChatSession } from '../data/chat/model';

export function SessionGroups({
  groups,
  row,
  others,
  closedLabel,
  empty,
}: {
  groups: Groups;
  row: (session: ChatSession) => ReactNode;
  others: { label: string; caption: string };
  closedLabel: string;
  /** Said when none is open. */
  empty: string;
}) {
  const [showClosed, setShowClosed] = useState(false);
  const section = (label: string, caption: string, sessions: ChatSession[]) =>
    sessions.length > 0 && (
      <section aria-label={label}>
        <p className="conversation-list-caption">{caption}</p>
        <div className="session-list">{sessions.map(row)}</div>
      </section>
    );
  return (
    <>
      {section('Needs you', 'Needs you', groups.needsYou)}
      {section(others.label, others.caption, groups.others)}
      {groups.needsYou.length + groups.others.length === 0 && (
        <p className="session-list-empty">{empty}</p>
      )}
      {showClosed
        ? section(closedLabel, 'Closed', groups.closed)
        : groups.closed.length > 0 && (
            <button type="button" className="session-show-closed" onClick={() => setShowClosed(true)}>
              Show closed ({groups.closed.length})
            </button>
          )}
    </>
  );
}
