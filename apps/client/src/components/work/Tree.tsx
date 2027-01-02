// The tree of work, from today's components/TelosOutcomesTree.tsx: its rows, on
// the Work page, in its search and under an item. Each level is read from the
// service when its row is opened, rather than filtered from one collection.
// Today's priority, sorting, categories and chats are not in the service's answers.

import { Link } from 'react-router-dom';
import { useWorkState } from '../../data/work/context';
import { ROOT } from '../../data/work/store';
import type { ListItem } from '../../data/work/types';
import { Icon, type IconName } from '../chat/Icon';
import { RefusalLine, levelLabel } from './parts';
import { itemPath, useTrail } from './trail';

function levelIcon(level: ListItem['workLevel']): IconName {
  return level === 'outcome' ? 'agents' : level === 'slice' ? 'worktree' : 'work';
}

export function Row({ item }: { item: ListItem }) {
  const expanded = useWorkState((s) => !!s.expanded[item.id]);
  const toggle = useWorkState((s) => s.toggle);
  const { onward } = useTrail();
  const { childCount, workLevel } = item;
  // With no count from the service, a row opens, and its level says if it is empty.
  const opens = childCount === undefined || childCount > 0;
  return (
    <li>
      <div className="work-tree-row">
        {opens ? (
          <button
            type="button"
            className="work-disclosure"
            aria-expanded={expanded}
            aria-label={`${expanded ? 'Collapse' : 'Expand'} ${item.summary}`}
            onClick={() => toggle(item.id)}
          >
            <Icon name={expanded ? 'down' : 'forward'} size={16} />
          </button>
        ) : (
          <span className="work-disclosure" />
        )}
        <span className="work-node-icon">
          <Icon name={levelIcon(workLevel)} size={16} />
        </span>
        <div className="work-node-copy">
          <Link className="work-node-title" to={itemPath(item.id)} state={onward}>
            {item.summary}
            {item.summaryTruncated && '…'}
          </Link>
          <div className="work-node-meta">
            {workLevel !== undefined && <span>{levelLabel(workLevel)}</span>}
            {childCount !== undefined && childCount > 0 && (
              <span>
                {childCount} {childCount === 1 ? 'child' : 'children'}
              </span>
            )}
          </div>
        </div>
        <div className="work-tree-row-end">
          <span className="work-node-status">{item.status}</span>
        </div>
      </div>
      {expanded && opens && <Level parentId={item.id} />}
    </li>
  );
}

/** One level of the tree: its rows, and what became of reading them. */
export function Level({ parentId }: { parentId: string | null }) {
  const branch = useWorkState((s) => s.branches[parentId ?? ROOT]);
  const loadBranch = useWorkState((s) => s.loadBranch);
  if (!branch) return null;
  const top = parentId === null;
  return (
    <>
      {branch.items.length > 0 && (
        <ul className="work-tree" aria-label={top ? 'Work items' : undefined}>
          {branch.items.map((item) => (
            <Row key={item.id} item={item} />
          ))}
        </ul>
      )}
      {branch.state === 'loading' && (
        <p role="status">{top ? 'Loading outcomes…' : 'Loading child work…'}</p>
      )}
      {branch.state === 'failed' && branch.refusal && (
        <RefusalLine refusal={branch.refusal}>
          <button type="button" className="work-secondary" onClick={() => void loadBranch(parentId)}>
            Try again
          </button>
        </RefusalLine>
      )}
      {branch.state === 'ready' && branch.items.length === 0 && (
        <p>{top ? 'No outcomes yet.' : 'No child work yet.'}</p>
      )}
      {branch.state === 'ready' && branch.nextCursor && (
        <button type="button" className="work-secondary" onClick={() => void loadBranch(parentId, true)}>
          Show more
        </button>
      )}
    </>
  );
}

export function CollapseAll({ parentId }: { parentId: string | null }) {
  const collapseAll = useWorkState((s) => s.collapseAll);
  return (
    <button type="button" onClick={() => collapseAll(parentId)}>
      Collapse all
    </button>
  );
}
