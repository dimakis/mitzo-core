// The Work tab: the work items as a tree of outcome, feature and slice, with
// search (docs/app.md 4.7). Ported from today's pages/TodoView.tsx and
// components/TelosOutcomesTree.tsx onto the Work controller. Search asks the
// service, which looks in titles, briefs and criteria, and lists what matches.

import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Icon } from '../components/chat/Icon';
import { Page } from '../components/Page';
import { RefusalLine } from '../components/work/parts';
import { CollapseAll, Level, Row } from '../components/work/Tree';
import { useRevalidateOnReturn, useWorkState } from '../data/work/context';
import '../styles/work.css';

/** How long typing pauses before the search is sent. */
const SEARCH_PAUSE_MS = 250;

function SearchResults() {
  const search = useWorkState((s) => s.search);
  const searchMore = useWorkState((s) => s.searchMore);
  if (!search) return null;
  return (
    <section aria-label="Search results">
      {search.items.length > 0 && (
        <ul className="work-tree">
          {search.items.map((item) => (
            <Row key={item.id} item={item} />
          ))}
        </ul>
      )}
      {search.state === 'loading' && <p role="status">Searching…</p>}
      {search.state === 'failed' && search.refusal && <RefusalLine refusal={search.refusal} />}
      {search.state === 'ready' && search.items.length === 0 && (
        <p role="status">No matching outcomes</p>
      )}
      {search.state === 'ready' && search.nextCursor && (
        <button type="button" className="work-secondary" onClick={() => void searchMore()}>
          Show more
        </button>
      )}
    </section>
  );
}

function Refresh({ onChange }: { onChange(refreshing: boolean): void }) {
  const revalidate = useWorkState((s) => s.revalidate);
  return (
    <button
      type="button"
      className="work-refresh"
      aria-label="Refresh work"
      onClick={() => {
        onChange(true);
        void revalidate({ kind: 'tree' }).finally(() => onChange(false));
      }}
    >
      <Icon name="retry" size={16} />
    </button>
  );
}

export function Work() {
  useRevalidateOnReturn({ kind: 'tree' });
  const readTree = useWorkState((s) => s.readTree);
  const query = useWorkState((s) => s.query);
  const setQuery = useWorkState((s) => s.setQuery);
  const treeTop = useWorkState((s) => s.treeTop);
  const leaveTree = useWorkState((s) => s.leaveTree);
  const [typed, setTyped] = useState(query);
  const [refreshing, setRefreshing] = useState(false);
  const section = useRef<HTMLElement>(null);

  // Read on demand: what the tree shows, each time the tab is opened.
  useEffect(() => {
    void readTree(null);
  }, [readTree]);

  // The rows read before are kept, so the list is at once as it was left.
  const [openedAt] = useState(treeTop);
  useLayoutEffect(() => {
    const list = section.current?.parentElement;
    if (!list) return;
    list.scrollTop = openedAt;
    return () => leaveTree(list.scrollTop);
  }, [openedAt, leaveTree]);

  useEffect(() => {
    if (typed === query) return;
    const timer = setTimeout(() => void setQuery(typed), SEARCH_PAUSE_MS);
    return () => clearTimeout(timer);
  }, [typed, query, setQuery]);

  const searched = query.trim();
  return (
    <Page
      title="Work"
      description="Your outcomes and their child work."
      actions={<Refresh onChange={setRefreshing} />}
      list
      className="work-page"
    >
      <section ref={section} className="work-outcomes" aria-label="Work">
        <div className="work-tree-toolbar">
          <label className="work-search">
            <Icon name="search" size={16} />
            <input
              type="search"
              aria-label="Search work items"
              placeholder="Search outcomes and work…"
              value={typed}
              onChange={(e) => setTyped(e.target.value)}
            />
          </label>
          <CollapseAll parentId={null} />
        </div>
        <div className="work-tree-label">
          {searched ? `Search: ${searched}` : 'Work items'}
          <span>Outcome → Feature → Slice</span>
        </div>
        {refreshing && <p role="status">Loading outcomes…</p>}
        {searched ? <SearchResults /> : <Level parentId={null} />}
      </section>
    </Page>
  );
}
