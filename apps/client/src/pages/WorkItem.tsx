// A work item's page (docs/app.md 4.7), from today's pages/TodoDetailView.tsx
// and components/TelosItemWorkspace.tsx onto the Work controller: its brief,
// child work and documents in tabs, with the rest under "Details & context".
// The edits, the updates and their notices are this client's own. The chats
// working on an item, and opening a session for a slice, need the kernel and
// come later.

import { useEffect, useState, type ReactNode } from 'react';
import { Link, useParams } from 'react-router-dom';
import { Icon } from '../components/chat/Icon';
import { Masthead } from '../components/Page';
import { Brief } from '../components/work/Brief';
import { Outputs } from '../components/work/Outputs';
import { RefusalLine, levelLabel, when } from '../components/work/parts';
import { itemPath, useTrail } from '../components/work/trail';
import { CollapseAll, Level } from '../components/work/Tree';
import { AddUpdate, EditBrief, WriteNotice } from '../components/work/Writes';
import { useRevalidateOnReturn, useWorkState } from '../data/work/context';
import type { Tab } from '../data/work/store';
import type { Item } from '../data/work/types';
import '../styles/work.css';

/** An item's title, from its own read or from a list that has it. */
function useTitle(itemId: string | null | undefined): string | undefined {
  return useWorkState((s) => {
    if (!itemId) return undefined;
    const lists = [...Object.values(s.branches), ...(s.search ? [s.search] : [])];
    return (
      s.pages[itemId]?.item?.summary ??
      lists.flatMap((list) => list.items).find((i) => i.id === itemId)?.summary
    );
  });
}

function Heading({ title, parentId, children }: { title: string; parentId?: string | null; children?: ReactNode }) {
  const { back, backState, onward } = useTrail();
  const parent = useTitle(parentId);
  return (
    <header className="work-item-heading">
      <Link className="work-back" aria-label="Back" to={back} state={backState}>
        <Icon name="back" size={20} />
      </Link>
      <div className="work-item-title">
        {parentId && (
          <Link to={itemPath(parentId)} state={onward}>
            {parent ?? 'Parent item'}
          </Link>
        )}
        <h1>{title}</h1>
        {children}
      </div>
    </header>
  );
}

function ChildWork({ item }: { item: Item }) {
  const readTree = useWorkState((s) => s.readTree);
  const some = item.children.length > 0;
  useEffect(() => {
    if (some) void readTree(item.id);
  }, [some, item.id, readTree]);
  return (
    <section>
      <h2>{item.workLevel === 'outcome' ? 'Features' : 'Child work'}</h2>
      {some ? (
        <section className="work-outcomes" aria-label="Child work">
          <div className="work-tree-toolbar">
            <CollapseAll parentId={item.id} />
          </div>
          <Level parentId={item.id} />
        </section>
      ) : (
        <p>No child work yet.</p>
      )}
    </section>
  );
}

function Updates({ item }: { item: Item }) {
  return (
    <section>
      <h2>Updates</h2>
      {item.updates.length === 0 ? (
        <p>No updates yet.</p>
      ) : (
        <ol className="work-updates" aria-label="Updates">
          {item.updates.map((u) => (
            <li key={`${u.sessionId}:${u.requestId}`}>
              <p className="work-prose">{u.note}</p>
              <span className="work-node-meta">
                <span>{when(u.createdAt)}</span>
                {u.oldStatus !== u.status && (
                  <span>
                    {u.oldStatus} → {u.status}
                  </span>
                )}
              </span>
            </li>
          ))}
        </ol>
      )}
    </section>
  );
}

function Details({ item, brief }: { item: Item; brief: boolean }) {
  return (
    <aside className="work-brief" aria-label="Details">
      <details>
        <summary>Details &amp; context</summary>
        {brief && (
          <section>
            <h2>Original brief</h2>
            <Brief text={item.intent} />
          </section>
        )}
        <h2>Why this matters</h2>
        <p>{item.rationale || 'Not recorded'}</p>
        <h2>Done when</h2>
        {item.acceptanceCriteria.length > 0 ? (
          <ul>
            {item.acceptanceCriteria.map((c, i) => (
              <li key={i}>{c}</li>
            ))}
          </ul>
        ) : (
          <p>Not recorded</p>
        )}
        <h2>Origin &amp; dates</h2>
        <dl>
          <dt>Updated</dt>
          <dd>{when(item.updatedAt)}</dd>
          <dt>Item</dt>
          <dd>{item.id}</dd>
          <dt>Revision</dt>
          <dd>{item.revision.slice(0, 12)}</dd>
        </dl>
      </details>
    </aside>
  );
}

function briefHeading(item: Item, parent: boolean): string {
  if (item.workLevel === 'outcome') return 'Coordination mandate';
  if (parent) return 'Overview';
  return item.workLevel === 'slice' ? 'This work item' : 'This item';
}

function Workspace({ item }: { item: Item }) {
  const page = useWorkState((s) => s.pages[item.id]);
  const saved = useWorkState((s) => s.tabs[item.id]);
  const setTab = useWorkState((s) => s.setTab);
  const revalidate = useWorkState((s) => s.revalidate);
  const dismissChanged = useWorkState((s) => s.dismissChanged);
  const [form, setForm] = useState<'none' | 'edit' | 'update'>('none');
  const [refreshing, setRefreshing] = useState(false);

  const closeForm = () => setForm('none');
  const open = (wanted: 'edit' | 'update') => setForm(form === wanted ? 'none' : wanted);
  // A slice has child work only when there is some; a feature or an outcome is made of it.
  const parent =
    item.workLevel === 'outcome' || item.workLevel === 'feature' || item.children.length > 0;
  const tabs: Tab[] = parent ? ['Overview', 'Work', 'Materials'] : ['Overview', 'Materials'];
  const tab = saved && tabs.includes(saved) ? saved : 'Overview';

  return (
    <article className="work-item-workspace">
      <Heading title={item.summary} parentId={item.parentId}>
        <span className="work-node-meta">
          {levelLabel(item.workLevel)} · {item.status}
        </span>
      </Heading>
      {page.state === 'failed' && page.refusal && (
        <RefusalLine refusal={page.refusal}>
          <p>The page shows the item as last read.</p>
        </RefusalLine>
      )}
      {page.changed && page.changed.length > 0 && page.write?.state !== 'conflict' && (
        <div className="work-notice" role="status">
          <p>Changed elsewhere since you opened it: {page.changed.join(', ')}.</p>
          <button type="button" className="work-secondary" onClick={() => dismissChanged(item.id)}>
            Dismiss
          </button>
        </div>
      )}
      {page.write && <WriteNotice itemId={item.id} write={page.write} onSettled={closeForm} />}
      <div className="work-item-actions">
        <button
          type="button"
          className="work-secondary"
          aria-pressed={form === 'edit'}
          onClick={() => open('edit')}
        >
          Edit the brief
        </button>
        <button
          type="button"
          className="work-secondary"
          aria-pressed={form === 'update'}
          onClick={() => open('update')}
        >
          Add an update
        </button>
        <button
          type="button"
          className="work-secondary"
          disabled={refreshing}
          onClick={() => {
            setRefreshing(true);
            void revalidate({ kind: 'item', itemId: item.id }).finally(() => setRefreshing(false));
          }}
        >
          Refresh
        </button>
      </div>
      {form === 'edit' && <EditBrief item={item} onDone={closeForm} />}
      {form === 'update' && <AddUpdate item={item} onDone={closeForm} />}
      <nav className="work-tabs" aria-label="Item views">
        {tabs.map((t) => (
          <button key={t} type="button" aria-pressed={t === tab} onClick={() => setTab(item.id, t)}>
            {t}
          </button>
        ))}
      </nav>
      <div className="work-dashboard">
        <div className="work-workspace-content">
          {tab === 'Overview' && (
            <section>
              <h2>{briefHeading(item, parent)}</h2>
              <Brief text={item.intent} />
            </section>
          )}
          {parent && tab !== 'Materials' && <ChildWork item={item} />}
          {tab === 'Overview' && (
            <section>
              <h2>Plans, documents &amp; outputs</h2>
              <Outputs itemId={item.id} />
            </section>
          )}
          {tab === 'Materials' && <Outputs itemId={item.id} />}
          {tab === 'Overview' && <Updates item={item} />}
        </div>
        <Details item={item} brief={tab !== 'Overview'} />
      </div>
    </article>
  );
}

function ItemPage({ itemId }: { itemId: string }) {
  useRevalidateOnReturn({ kind: 'item', itemId });
  const page = useWorkState((s) => s.pages[itemId]);
  const open = useWorkState((s) => s.open);
  const title = useTitle(itemId);

  // Read on demand, each time an item's page is opened.
  useEffect(() => {
    void open(itemId);
  }, [itemId, open]);

  if (page?.item) return <Workspace item={page.item} />;
  return (
    <article className="work-item-workspace">
      <Heading title={title ?? 'Work'} />
      {page?.state === 'failed' && page.refusal ? (
        <RefusalLine refusal={page.refusal}>
          <button type="button" className="work-secondary" onClick={() => void open(itemId)}>
            Try again
          </button>
        </RefusalLine>
      ) : (
        <p role="status">Loading item…</p>
      )}
    </article>
  );
}

export function WorkItem() {
  const { itemId = '' } = useParams();
  return (
    <Masthead>
      {/* Each item starts at its own top, with no form of the last one's. */}
      <main key={itemId} className="workspace-page work-item-page">
        <ItemPage itemId={itemId} />
      </main>
    </Masthead>
  );
}
