// The Work tab: the work items as a tree of outcome, feature and slice, with
// search (docs/app.md 4.7). Ported from today's outcomes tree
// onto the Work controller: each level is read from the
// service when it is opened, rather than filtered from one whole collection,
// and search asks the service. Today's categories, pins, sorting, priorities
// and chat entries are not carried: the service's interface has none of
// them, and chats arrive with the kernel.

import { useEffect, useState } from 'react';
import { Link } from 'react-router-dom';
import { Page } from '../components/Page';
import { Chevron, RefusalLine } from '../components/work';
import { useRevalidateOnReturn, useWorkState } from '../data/work/context';
import { ROOT } from '../data/work/store';
import type { ListItem } from '../data/work/types';
import '../styles/work.css';

/** How long typing pauses before the search is sent. */
const SEARCH_PAUSE_MS = 250;

function Row({ item }: { item: ListItem }) {
  const expanded = useWorkState((s) => !!s.expanded[item.id]);
  const toggle = useWorkState((s) => s.toggle);
  return (
    <li>
      <div className="work-tree-row">
        <button
          type="button"
          className="work-disclosure"
          aria-expanded={expanded}
          aria-label={`${expanded ? 'Collapse' : 'Expand'} ${item.summary}`}
          onClick={() => toggle(item.id)}
        >
          <Chevron open={expanded} />
        </button>
        <div className="work-node-copy">
          <Link className="work-node-title" to={`/work/${encodeURIComponent(item.id)}`}>
            {item.summary}
            {item.summaryTruncated && '…'}
          </Link>
        </div>
        <span className="work-node-status">{item.status}</span>
      </div>
      {expanded && <Level parentId={item.id} />}
    </li>
  );
}

function Level({ parentId }: { parentId: string | null }) {
  const branch = useWorkState((s) => s.branches[parentId ?? ROOT]);
  const loadBranch = useWorkState((s) => s.loadBranch);
  if (!branch) return null;
  return (
    <>
      {branch.items.length > 0 && (
        <ul className="work-tree" aria-label={parentId ? undefined : 'Work items'}>
          {branch.items.map((item) => (
            <Row key={item.id} item={item} />
          ))}
        </ul>
      )}
      {branch.state === 'loading' && (
        <p className="work-quiet" role="status">
          Reading…
        </p>
      )}
      {branch.state === 'failed' && branch.refusal && (
        <RefusalLine refusal={branch.refusal}>
          <button type="button" onClick={() => void loadBranch(parentId)}>
            Try again
          </button>
        </RefusalLine>
      )}
      {branch.state === 'ready' && branch.items.length === 0 && (
        <p className="work-quiet">{parentId ? 'No child work.' : 'No work items yet.'}</p>
      )}
      {branch.state === 'ready' && branch.nextCursor && (
        <button type="button" className="work-more" onClick={() => void loadBranch(parentId, true)}>
          Show more
        </button>
      )}
    </>
  );
}

function SearchResults() {
  const search = useWorkState((s) => s.search);
  const searchMore = useWorkState((s) => s.searchMore);
  if (!search) return null;
  return (
    <section aria-label="Search results">
      {search.items.length > 0 && (
        <ul className="work-tree">
          {search.items.map((item) => (
            <li key={item.id}>
              <div className="work-tree-row">
                <div className="work-node-copy">
                  <Link className="work-node-title" to={`/work/${encodeURIComponent(item.id)}`}>
                    {item.summary}
                    {item.summaryTruncated && '…'}
                  </Link>
                </div>
                <span className="work-node-status">{item.status}</span>
              </div>
            </li>
          ))}
        </ul>
      )}
      {search.state === 'loading' && (
        <p className="work-quiet" role="status">
          Searching…
        </p>
      )}
      {search.state === 'failed' && search.refusal && <RefusalLine refusal={search.refusal} />}
      {search.state === 'ready' && search.items.length === 0 && (
        <p className="work-quiet" role="status">
          No matching work items.
        </p>
      )}
      {search.state === 'ready' && search.nextCursor && (
        <button type="button" className="work-more" onClick={() => void searchMore()}>
          Show more
        </button>
      )}
    </section>
  );
}

export function Work() {
  useRevalidateOnReturn({ kind: 'tree' });
  const loadBranch = useWorkState((s) => s.loadBranch);
  const query = useWorkState((s) => s.query);
  const setQuery = useWorkState((s) => s.setQuery);
  const [typed, setTyped] = useState(query);

  // Read on demand: the tree's top level each time the tab is opened.
  useEffect(() => {
    void loadBranch(null);
  }, [loadBranch]);

  useEffect(() => {
    if (typed === query) return;
    const timer = setTimeout(() => void setQuery(typed), SEARCH_PAUSE_MS);
    return () => clearTimeout(timer);
  }, [typed, query, setQuery]);

  return (
    <Page title="Work" description="Your outcomes and their child work." list>
      <section className="work-outcomes" aria-label="Work">
        <div className="work-tree-toolbar">
          <label className="work-search">
            <input
              type="search"
              aria-label="Search work items"
              placeholder="Search titles, briefs and criteria…"
              value={typed}
              onChange={(e) => setTyped(e.target.value)}
            />
          </label>
        </div>
        <div className="work-tree-label">
          {query.trim() ? `Search: ${query.trim()}` : 'Work items'}
          <span>Outcome → Feature → Slice</span>
        </div>
        {query.trim() ? <SearchResults /> : <Level parentId={null} />}
      </section>
    </Page>
  );
}
