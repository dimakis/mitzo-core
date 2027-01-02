// What the owner writes from an item's page, and what became of it: an edit of
// the brief, or an update. Today's page has neither. Each write names the
// revision its form started from; one refused because the item moved on keeps
// the owner's change to apply again.

import { useState, type FormEvent } from 'react';
import { useWorkState } from '../../data/work/context';
import type { Write } from '../../data/work/store';
import {
  SETTABLE_STATES,
  type BriefFields,
  type EditInput,
  type Item,
  type SettableState,
} from '../../data/work/types';
import { RefusalLine } from './parts';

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

export function EditBrief({ item, onDone }: { item: Item; onDone(): void }) {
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
        <button type="button" className="work-secondary" onClick={onDone}>
          Cancel
        </button>
      </div>
    </form>
  );
}

export function AddUpdate({ item, onDone }: { item: Item; onDone(): void }) {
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
        <button type="button" className="work-secondary" onClick={onDone}>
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

export function WriteNotice({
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
            className="work-secondary"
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
        <button type="button" className="work-secondary" onClick={() => dismiss(itemId)}>
          Dismiss
        </button>
      </div>
    </RefusalLine>
  ) : null;
}
