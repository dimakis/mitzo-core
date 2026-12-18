// A work item's page: its brief, criteria, state, child work, updates and
// artifacts (docs/app.md 4.7). Ported from today's item workspace
// onto the Work controller. From here the owner edits
// the brief, adds an update, changes the state and opens an artifact. Each
// write names the revision on screen; a write refused because the item moved
// on reloads it, says what changed, and keeps the owner's change to apply
// again. The chats working on an item, and opening a session for a slice,
// need the kernel and come later.

import { useEffect, useState, type FormEvent } from 'react';
import { Link, useParams } from 'react-router-dom';
import { TabBar } from '../components/TabBar';
import { Chevron, RefusalLine, bytes, levelLabel, when } from '../components/work';
import { useRevalidateOnReturn, useWorkState } from '../data/work/context';
import type { Write } from '../data/work/store';
import {
  SETTABLE_STATES,
  type ArtifactMeta,
  type BriefFields,
  type EditInput,
  type Item,
  type SettableState,
} from '../data/work/types';
import '../styles/work.css';

function criteriaOf(text: string): string[] {
  return text
    .split('\n')
    .map((l) => l.trim())
    .filter(Boolean);
}

/** The brief fields a draft changes, against the item it was started from. */
function changedFields(base: Item, draft: Draft): BriefFields {
  const out: BriefFields = {};
  if (draft.summary.trim() !== base.summary) out.summary = draft.summary.trim();
  if (draft.intent.trim() !== base.intent) out.intent = draft.intent.trim();
  if (draft.rationale.trim() !== base.rationale) out.rationale = draft.rationale.trim();
  const criteria = criteriaOf(draft.criteria);
  if (JSON.stringify(criteria) !== JSON.stringify(base.acceptanceCriteria))
    out.acceptanceCriteria = criteria;
  return out;
}

interface Draft {
  summary: string;
  intent: string;
  rationale: string;
  criteria: string;
  note: string;
}

function EditBrief({ item, onDone }: { item: Item; onDone(): void }) {
  const edit = useWorkState((s) => s.edit);
  const sending = useWorkState((s) => s.pages[item.id]?.write?.state === 'sending');
  // The draft starts from the item as it was when editing began. A newer read
  // does not change it; the service decides whether it still applies.
  const [base] = useState(item);
  const [draft, setDraft] = useState<Draft>({
    summary: item.summary,
    intent: item.intent,
    rationale: item.rationale,
    criteria: item.acceptanceCriteria.join('\n'),
    note: '',
  });
  const fields = changedFields(base, draft);
  const canSave = Object.keys(fields).length > 0 && draft.note.trim().length > 0 && !sending;
  const field = (k: keyof Draft) => ({
    value: draft[k],
    onChange: (e: { target: { value: string } }) => setDraft({ ...draft, [k]: e.target.value }),
  });
  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!canSave) return;
    if (await edit(item.id, fields, draft.note.trim(), base.revision)) onDone();
  }
  return (
    <form className="work-form" aria-label="Edit the brief" onSubmit={(e) => void submit(e)}>
      <label>
        Title
        <input maxLength={240} {...field('summary')} />
      </label>
      <label>
        Brief
        <textarea rows={5} {...field('intent')} />
      </label>
      <label>
        Why this matters
        <textarea rows={3} {...field('rationale')} />
      </label>
      <label>
        Done when (one per line)
        <textarea rows={4} {...field('criteria')} />
      </label>
      <label>
        Note for the record
        <input {...field('note')} placeholder="What changed, and why" />
      </label>
      <div className="work-actions">
        <button type="submit" className="btn-primary" disabled={!canSave}>
          {sending ? 'Saving…' : 'Save'}
        </button>
        <button type="button" onClick={onDone}>
          Cancel
        </button>
      </div>
    </form>
  );
}

function AddUpdate({ item, onDone }: { item: Item; onDone(): void }) {
  const update = useWorkState((s) => s.update);
  // Like the brief's draft, an update is written against the item as it was
  // when the form opened.
  const [base] = useState(item);
  const sending = useWorkState((s) => s.pages[item.id]?.write?.state === 'sending');
  const [note, setNote] = useState('');
  const [state, setState] = useState<'' | SettableState>('');
  const canSave = note.trim().length > 0 && !sending;
  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!canSave) return;
    if (await update(item.id, note.trim(), state || undefined, base.revision)) onDone();
  }
  return (
    <form className="work-form" aria-label="Add an update" onSubmit={(e) => void submit(e)}>
      <label>
        Update
        <textarea rows={3} value={note} onChange={(e) => setNote(e.target.value)} />
      </label>
      <label>
        State
        <select value={state} onChange={(e) => setState(e.target.value as '' | SettableState)}>
          <option value="">Keep {base.status}</option>
          {SETTABLE_STATES.filter((s) => s !== base.status).map((s) => (
            <option key={s} value={s}>
              {s}
            </option>
          ))}
        </select>
      </label>
      <div className="work-actions">
        <button type="submit" className="btn-primary" disabled={!canSave}>
          {sending ? 'Saving…' : 'Add update'}
        </button>
        <button type="button" onClick={onDone}>
          Cancel
        </button>
      </div>
    </form>
  );
}

/** What a kept write would change, in words. */
function describeWrite(write: Write): string {
  if (write.kind === 'update') {
    const status = 'status' in write.input ? write.input.status : undefined;
    return `Your update “${write.input.note}”${status ? `, setting the state to ${status}` : ''}.`;
  }
  const input = write.input as EditInput;
  const parts = [
    input.summary !== undefined && 'the title',
    input.intent !== undefined && 'the brief',
    input.rationale !== undefined && 'why it matters',
    input.acceptanceCriteria !== undefined && 'when it is done',
  ].filter(Boolean);
  return `Your edit of ${parts.join(', ')}.`;
}

function WriteNotice({
  itemId,
  write,
  onSettled,
}: {
  itemId: string;
  write: Write;
  onSettled(): void;
}) {
  const resend = useWorkState((s) => s.resend);
  const reapply = useWorkState((s) => s.reapply);
  const dismiss = useWorkState((s) => s.dismissWrite);
  const changed = useWorkState((s) => s.pages[itemId]?.changed);
  if (write.state === 'sending') {
    return (
      <p className="work-quiet" role="status">
        Saving…
      </p>
    );
  }
  if (write.state === 'conflict') {
    return (
      <div className="work-notice work-conflict" role="alert">
        <p>
          This item changed since you opened it. Nothing was written.
          {changed?.length ? ` Changed: ${changed.join(', ')}.` : ''}
        </p>
        <p>{describeWrite(write)} It is kept; the page now shows the item as it is.</p>
        <div className="work-actions">
          <button type="button" className="btn-primary" onClick={() => void reapply(itemId).then((ok) => ok && onSettled())}>
            Apply my change to this version
          </button>
          <button
            type="button"
            onClick={() => {
              dismiss(itemId);
              onSettled();
            }}
          >
            Discard my change
          </button>
        </div>
      </div>
    );
  }
  return write.refusal ? (
    <RefusalLine refusal={write.refusal}>
      {write.state === 'uncertain' && <p>{describeWrite(write)} It may or may not have been saved.</p>}
      <div className="work-actions">
        {write.state === 'uncertain' && (
          <button type="button" className="btn-primary" onClick={() => void resend(itemId).then((ok) => ok && onSettled())}>
            Send again
          </button>
        )}
        <button type="button" onClick={() => dismiss(itemId)}>
          Dismiss
        </button>
      </div>
    </RefusalLine>
  ) : null;
}

function ArtifactReader({ id }: { id: string }) {
  const reader = useWorkState((s) => s.readers[id]);
  const readMore = useWorkState((s) => s.readMore);
  if (!reader) return null;
  const { meta } = reader;
  return (
    <div className="work-reader" aria-label={`Reading ${meta.title}`}>
      <p className="work-quiet">
        Read {bytes(reader.read)} of {bytes(meta.size)} · revision {meta.revision}
      </p>
      {reader.binary ? (
        <p>This document is not text, so it is not shown here.</p>
      ) : (
        <pre className="work-artifact-text">{reader.text}</pre>
      )}
      {reader.state === 'loading' && (
        <p className="work-quiet" role="status">
          Reading…
        </p>
      )}
      {reader.state === 'failed' && reader.refusal && (
        <RefusalLine refusal={reader.refusal}>
          {reader.refusal.code !== 'artifact_not_found' && (
            <button type="button" onClick={() => void readMore(id)}>
              Try again
            </button>
          )}
        </RefusalLine>
      )}
      {reader.state === 'ready' && reader.nextOffset !== null && !reader.binary && (
        <button type="button" className="work-more" onClick={() => void readMore(id)}>
          Read more
        </button>
      )}
    </div>
  );
}

function Artifacts({ itemId }: { itemId: string }) {
  const artifacts = useWorkState((s) => s.artifacts[itemId]);
  const readers = useWorkState((s) => s.readers);
  const openArtifact = useWorkState((s) => s.openArtifact);
  if (!artifacts) return null;
  const open = (meta: ArtifactMeta) => {
    const reader = readers[meta.id];
    if (!reader || reader.meta.revision !== meta.revision) void openArtifact(meta);
  };
  return (
    <section>
      <h2>Plans, documents &amp; outputs</h2>
      {artifacts.state === 'failed' && artifacts.refusal && <RefusalLine refusal={artifacts.refusal} />}
      {artifacts.state === 'ready' && artifacts.list.length === 0 && (
        <p className="work-quiet">No saved documents.</p>
      )}
      <ul className="work-list">
        {artifacts.list.map((meta) => (
          <li key={meta.id}>
            <button type="button" className="work-link" onClick={() => open(meta)}>
              {meta.title}
            </button>
            <span className="work-node-meta">
              <span>{meta.filename}</span>
              <span>{bytes(meta.size)}</span>
              <span>{when(meta.createdAt)}</span>
            </span>
            {readers[meta.id] && <ArtifactReader id={meta.id} />}
          </li>
        ))}
      </ul>
      {/* A document being read that is no longer listed keeps its reader, with what happened. */}
      {Object.values(readers)
        .filter((r) => r.meta.itemId === itemId && !artifacts.list.some((m) => m.id === r.meta.id))
        .map((r) => (
          <div key={r.meta.id}>
            <p className="work-quiet">{r.meta.title}</p>
            <ArtifactReader id={r.meta.id} />
          </div>
        ))}
    </section>
  );
}

export function WorkItem() {
  const { itemId = '' } = useParams();
  useRevalidateOnReturn({ kind: 'item', itemId });
  const page = useWorkState((s) => s.pages[itemId]);
  const open = useWorkState((s) => s.open);
  const dismissChanged = useWorkState((s) => s.dismissChanged);
  const parentSummary = useWorkState((s) => {
    const parentId = s.pages[itemId]?.item?.parentId;
    if (!parentId) return undefined;
    return (
      s.pages[parentId]?.item?.summary ??
      Object.values(s.branches)
        .flatMap((b) => b.items)
        .find((i) => i.id === parentId)?.summary
    );
  });
  const [form, setForm] = useState<'none' | 'edit' | 'update'>('none');

  // Read on demand, each time an item's page is opened.
  useEffect(() => {
    setForm('none');
    void open(itemId);
  }, [itemId, open]);

  const item = page?.item;
  if (!item) {
    return (
      <main className="work-page">
        <TabBar />
        <Link to="/work">Back to work</Link>
        {page?.state === 'failed' && page.refusal ? (
          <RefusalLine refusal={page.refusal}>
            <button type="button" onClick={() => void open(itemId)}>
              Try again
            </button>
          </RefusalLine>
        ) : (
          <p className="work-quiet" role="status">
            Reading…
          </p>
        )}
      </main>
    );
  }
  const parentLink = item.parentId ? `/work/${encodeURIComponent(item.parentId)}` : '/work';
  return (
    <main className="work-page">
      <TabBar />
      <article className="work-item-workspace">
        <header className="work-item-heading">
          <Link to={parentLink} aria-label="Back" className="work-back">
            <span className="work-flip">
              <Chevron open={false} />
            </span>
          </Link>
          <div className="work-item-title">
            {item.parentId && <Link to={parentLink}>{parentSummary ?? 'Parent item'}</Link>}
            <h1>{item.summary}</h1>
            <span className="work-node-meta">
              <span>{levelLabel(item.workLevel)}</span>
              <span>{item.status}</span>
              <span>Updated {when(item.updatedAt)}</span>
            </span>
          </div>
        </header>
        {page.state === 'failed' && page.refusal && (
          <RefusalLine refusal={page.refusal}>
            <p>The page shows the item as last read.</p>
          </RefusalLine>
        )}
        {page.changed && page.changed.length > 0 && !(page.write?.state === 'conflict') && (
          <div className="work-notice" role="status">
            <p>Changed elsewhere since you opened it: {page.changed.join(', ')}.</p>
            <button type="button" onClick={() => dismissChanged(itemId)}>
              Dismiss
            </button>
          </div>
        )}
        {page.write && <WriteNotice itemId={itemId} write={page.write} onSettled={() => setForm('none')} />}
        <div className="work-actions work-item-actions">
          <button type="button" aria-pressed={form === 'edit'} onClick={() => setForm(form === 'edit' ? 'none' : 'edit')}>
            Edit the brief
          </button>
          <button
            type="button"
            aria-pressed={form === 'update'}
            onClick={() => setForm(form === 'update' ? 'none' : 'update')}
          >
            Add an update
          </button>
        </div>
        {form === 'edit' && <EditBrief key={item.id} item={item} onDone={() => setForm('none')} />}
        {form === 'update' && <AddUpdate key={item.id} item={item} onDone={() => setForm('none')} />}
        <div className="work-dashboard">
          <div className="work-workspace-content">
            <section>
              <h2>Brief</h2>
              <p className="work-prose">{item.intent || 'Not recorded'}</p>
            </section>
            <section>
              <h2>{item.workLevel === 'outcome' ? 'Features' : 'Child work'}</h2>
              {item.children.length === 0 ? (
                <p className="work-quiet">No child work.</p>
              ) : (
                <ul className="work-list">
                  {item.children.map((c) => (
                    <li key={c.id}>
                      <Link to={`/work/${encodeURIComponent(c.id)}`}>{c.summary}</Link>{' '}
                      <span className="work-node-status">{c.status}</span>
                    </li>
                  ))}
                </ul>
              )}
            </section>
            <Artifacts itemId={item.id} />
            <section>
              <h2>Updates</h2>
              {item.updates.length === 0 ? (
                <p className="work-quiet">No updates yet.</p>
              ) : (
                <ol className="work-list" aria-label="Updates">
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
          </div>
          <aside className="work-brief" aria-label="Details">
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
            <h2>Identity</h2>
            <dl>
              <dt>Item</dt>
              <dd>{item.id}</dd>
              <dt>Revision</dt>
              <dd>{item.revision.slice(0, 12)}</dd>
            </dl>
          </aside>
        </div>
      </article>
    </main>
  );
}
