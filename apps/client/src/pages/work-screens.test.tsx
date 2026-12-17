// Slice 3's acceptance tests (docs/app.md section 9), against the stub of
// the work-item service's interface: the tree, search and an item's page; an
// edit against a stale revision reloads, shows the change and overwrites
// nothing; a change made by another writer appears; an artifact larger than
// one read opens by range. No model, no kernel, no real store.

import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter, Route, Routes } from 'react-router-dom';
import { describe, expect, it } from 'vitest';
import { WorkProvider } from '../data/work/context';
import { createWorkService, workRefusal } from '../data/work/service';
import { createWorkStore } from '../data/work/store';
import { createWorkStub, stubFetch, type WorkStub } from '../data/work/stub';
import { READ_LIMIT } from '../data/work/types';
import { Work } from './Work';
import { WorkItem } from './WorkItem';

function seed() {
  return createWorkStub({
    items: [
      {
        id: 'o1',
        summary: 'Ship the new application',
        workLevel: 'outcome',
        intent: 'One application on the kernel.',
        rationale: 'Retire the old one.',
        acceptanceCriteria: ['The owner uses it daily'],
      },
      { id: 'f1', summary: 'Work tab', parentId: 'o1', workLevel: 'feature', intent: 'Port it.' },
      {
        id: 's1',
        summary: 'Tree and search',
        parentId: 'f1',
        workLevel: 'slice',
        intent: 'The tree, and search over it.',
        rationale: 'The owner finds work.',
        acceptanceCriteria: ['The tree opens', 'Search finds an item'],
      },
      { id: 'o2', summary: 'Garden shed', intent: 'Build a shed.' },
    ],
    artifacts: [
      { id: 'a'.repeat(32), itemId: 's1', filename: 'plan.md', title: 'The plan', content: '# Plan\nSmall.' },
    ],
  });
}

function renderAt(stub: WorkStub, path: string, fetchImpl: typeof fetch = stubFetch(stub)) {
  const store = createWorkStore(createWorkService(fetchImpl));
  render(
    <WorkProvider value={store}>
      <MemoryRouter initialEntries={[path]}>
        <Routes>
          <Route path="/" element={<p>Chats</p>} />
          <Route path="/work" element={<Work />} />
          <Route path="/work/:itemId" element={<WorkItem />} />
        </Routes>
      </MemoryRouter>
    </WorkProvider>,
  );
  return store;
}

const calls = (stub: WorkStub, op: string) => stub.calls.filter((c) => c.op === op);

describe('the tree', () => {
  it('reads the top level, opens a level on demand, and opens an item', async () => {
    const stub = seed();
    const user = userEvent.setup();
    renderAt(stub, '/work');
    const tree = await screen.findByRole('list', { name: 'Work items' });
    expect(within(tree).getByRole('link', { name: 'Ship the new application' })).toBeInTheDocument();
    expect(within(tree).getByRole('link', { name: 'Garden shed' })).toBeInTheDocument();
    expect(screen.queryByText('Work tab')).toBeNull();
    expect(calls(stub, 'items/list')[0].body).toEqual({ parentId: null, limit: 100 });

    await user.click(screen.getByRole('button', { name: 'Expand Ship the new application' }));
    await user.click(await screen.findByRole('button', { name: 'Expand Work tab' }));
    expect(calls(stub, 'items/list').map((c) => (c.body as { parentId: string }).parentId)).toEqual([
      null,
      'o1',
      'f1',
    ]);
    await user.click(await screen.findByRole('link', { name: 'Tree and search' }));
    expect(await screen.findByRole('heading', { level: 1, name: 'Tree and search' })).toBeInTheDocument();
  });

  it('shows a level that cannot be read, in words, and reads it again', async () => {
    const stub = seed();
    stub.unavailable = true;
    const user = userEvent.setup();
    renderAt(stub, '/work');
    expect(await screen.findByText(/cannot use its store/)).toBeInTheDocument();
    stub.unavailable = false;
    await user.click(screen.getByRole('button', { name: 'Try again' }));
    expect(await screen.findByRole('link', { name: 'Garden shed' })).toBeInTheDocument();
  });
});

describe('search', () => {
  it('asks the service and shows only what matches', async () => {
    const stub = seed();
    const user = userEvent.setup();
    renderAt(stub, '/work');
    await screen.findByRole('link', { name: 'Garden shed' });
    await user.type(screen.getByRole('searchbox', { name: 'Search work items' }), 'search over');
    const results = await screen.findByRole('region', { name: 'Search results' });
    await waitFor(() =>
      expect(within(results).getByRole('link', { name: 'Tree and search' })).toBeInTheDocument(),
    );
    expect(within(results).queryByRole('link', { name: 'Garden shed' })).toBeNull();
    expect(calls(stub, 'items/list').at(-1)?.body).toEqual({ query: 'search over', limit: 20 });

    await user.clear(screen.getByRole('searchbox', { name: 'Search work items' }));
    expect(await screen.findByRole('list', { name: 'Work items' })).toBeInTheDocument();
  });

  it('says when nothing matches', async () => {
    const stub = seed();
    const user = userEvent.setup();
    renderAt(stub, '/work');
    await user.type(screen.getByRole('searchbox', { name: 'Search work items' }), 'nothing like this');
    expect(await screen.findByText('No matching work items.')).toBeInTheDocument();
  });
});

describe("an item's page", () => {
  it('shows its brief, criteria, state, children, updates and artifacts', async () => {
    const stub = seed();
    stub.write.update('f1', 'Started the port');
    renderAt(stub, '/work/f1');
    expect(await screen.findByRole('heading', { level: 1, name: 'Work tab' })).toBeInTheDocument();
    expect(screen.getByText('Port it.')).toBeInTheDocument();
    expect(screen.getByText('Feature')).toBeInTheDocument();
    expect(screen.getAllByText('active').length).toBeGreaterThan(0);
    expect(screen.getByRole('link', { name: 'Tree and search' })).toBeInTheDocument();
    expect(within(screen.getByRole('list', { name: 'Updates' })).getByText('Started the port')).toBeInTheDocument();

    renderAt(stub, '/work/s1');
    expect(await screen.findByText('Search finds an item')).toBeInTheDocument();
    expect(await screen.findByRole('button', { name: 'The plan' })).toBeInTheDocument();
  });

  it('edits the brief against the revision on screen', async () => {
    const stub = seed();
    const user = userEvent.setup();
    renderAt(stub, '/work/s1');
    await screen.findByRole('heading', { level: 1, name: 'Tree and search' });
    const shown = stub.read('s1').revision;
    await user.click(screen.getByRole('button', { name: 'Edit the brief' }));
    const form = screen.getByRole('form', { name: 'Edit the brief' });
    await user.clear(within(form).getByLabelText('Why this matters'));
    await user.type(within(form).getByLabelText('Why this matters'), 'So work is found.');
    await user.type(within(form).getByLabelText('Note for the record'), 'Sharper why');
    await user.click(within(form).getByRole('button', { name: 'Save' }));

    expect(await screen.findByText('So work is found.')).toBeInTheDocument();
    expect(screen.queryByRole('form', { name: 'Edit the brief' })).toBeNull();
    const sent = calls(stub, 'items/edit')[0].body as Record<string, unknown>;
    expect(sent).toMatchObject({ itemId: 's1', expectedRevision: shown, rationale: 'So work is found.' });
    // Only the field that changed is sent.
    expect(sent).not.toHaveProperty('summary');
    expect(stub.read('s1').rationale).toBe('So work is found.');
    // The owner's own write is not reported as someone else's change.
    expect(screen.queryByText(/Changed elsewhere/)).toBeNull();
  });

  it('adds an update and changes the state', async () => {
    const stub = seed();
    const user = userEvent.setup();
    renderAt(stub, '/work/o2');
    await screen.findByRole('heading', { level: 1, name: 'Garden shed' });
    await user.click(screen.getByRole('button', { name: 'Add an update' }));
    const form = screen.getByRole('form', { name: 'Add an update' });
    await user.type(within(form).getByLabelText('Update'), 'Roof is on');
    await user.selectOptions(within(form).getByLabelText('State'), 'completed');
    await user.click(within(form).getByRole('button', { name: 'Add update' }));
    expect(await screen.findByText('Roof is on')).toBeInTheDocument();
    expect(stub.read('o2').status).toBe('completed');
    expect(screen.getByText('active → completed')).toBeInTheDocument();
  });

  it('says why an item cannot be completed before its children', async () => {
    const stub = seed();
    const user = userEvent.setup();
    renderAt(stub, '/work/f1');
    await screen.findByRole('heading', { level: 1, name: 'Work tab' });
    await user.click(screen.getByRole('button', { name: 'Add an update' }));
    const form = screen.getByRole('form', { name: 'Add an update' });
    await user.type(within(form).getByLabelText('Update'), 'Done?');
    await user.selectOptions(within(form).getByLabelText('State'), 'completed');
    await user.click(within(form).getByRole('button', { name: 'Add update' }));
    expect(await screen.findByText(/Complete the children first/)).toBeInTheDocument();
    expect(stub.read('f1').status).toBe('active');
    // The draft is still there to send later.
    expect(within(form).getByLabelText('Update')).toHaveValue('Done?');
  });
});

describe('an edit against a stale revision', () => {
  it('reloads the item, shows what changed, and overwrites nothing', async () => {
    const stub = seed();
    const user = userEvent.setup();
    renderAt(stub, '/work/s1');
    await screen.findByRole('heading', { level: 1, name: 'Tree and search' });
    await user.click(screen.getByRole('button', { name: 'Edit the brief' }));
    const form = screen.getByRole('form', { name: 'Edit the brief' });
    await user.clear(within(form).getByLabelText('Title'));
    await user.type(within(form).getByLabelText('Title'), 'Tree, search and filters');
    await user.type(within(form).getByLabelText('Note for the record'), 'Broader');

    // Another writer changes the item while the owner is editing.
    expect(stub.write.edit('s1', { summary: 'Tree and full-text search' }).status).toBe(200);
    const theirs = stub.read('s1');

    await user.click(within(form).getByRole('button', { name: 'Save' }));
    const notice = await screen.findByRole('alert');
    expect(notice).toHaveTextContent('This item changed since you opened it. Nothing was written.');
    expect(notice).toHaveTextContent('Changed: Title, Updates.');
    expect(notice).toHaveTextContent('Your edit of the title.');
    // The page shows the item as it is now; the store has the other writer's change only.
    expect(await screen.findByRole('heading', { level: 1, name: 'Tree and full-text search' })).toBeInTheDocument();
    expect(stub.read('s1')).toEqual(theirs);
    // The owner's draft is kept.
    expect(within(form).getByLabelText('Title')).toHaveValue('Tree, search and filters');

    // Applying it again is a new request, against the revision now shown.
    await user.click(within(notice).getByRole('button', { name: 'Apply my change to this version' }));
    expect(await screen.findByRole('heading', { level: 1, name: 'Tree, search and filters' })).toBeInTheDocument();
    const [first, second] = calls(stub, 'items/edit')
      .slice(-2)
      .map((c) => c.body as Record<string, string>);
    expect(second.expectedRevision).toBe(theirs.revision);
    expect(second.requestId).not.toBe(first.requestId);
    expect(stub.read('s1').updates.map((u) => u.note)).toEqual(['Broader', 'Edited elsewhere']);
  });

  it('discarding the kept change writes nothing', async () => {
    const stub = seed();
    const user = userEvent.setup();
    renderAt(stub, '/work/o2');
    await screen.findByRole('heading', { level: 1, name: 'Garden shed' });
    await user.click(screen.getByRole('button', { name: 'Add an update' }));
    await user.type(screen.getByLabelText('Update'), 'Mine');
    stub.write.update('o2', 'Theirs', 'acknowledged');
    await user.click(screen.getByRole('button', { name: 'Add update' }));
    const notice = await screen.findByRole('alert');
    expect(notice).toHaveTextContent('Changed: State, Updates.');
    await user.click(within(notice).getByRole('button', { name: 'Discard my change' }));
    expect(screen.queryByRole('alert')).toBeNull();
    expect(stub.read('o2').updates.map((u) => u.note)).toEqual(['Theirs']);
  });
});

describe('a change made by another writer', () => {
  it('appears when the page comes back into view, naming what changed', async () => {
    const stub = seed();
    renderAt(stub, '/work/s1');
    await screen.findByRole('heading', { level: 1, name: 'Tree and search' });
    stub.write.update('s1', 'Picked up by an agent', 'acknowledged');
    stub.write.edit('s1', { acceptanceCriteria: ['The tree opens', 'Search finds an item', 'It is fast'] });

    await act(async () => {
      fireEvent(window, new Event('focus'));
    });
    expect(await screen.findByText('Picked up by an agent')).toBeInTheDocument();
    expect(screen.getByText('It is fast')).toBeInTheDocument();
    expect(screen.getByRole('status')).toHaveTextContent(
      'Changed elsewhere since you opened it: State, Done when, Updates.',
    );
    // On demand only: nothing is read while nothing happens.
    const reads = calls(stub, 'items/get').length;
    await new Promise((r) => setTimeout(r, 50));
    expect(calls(stub, 'items/get').length).toBe(reads);
  });

  it('appears in the tree when the tab comes back into view', async () => {
    const stub = seed();
    renderAt(stub, '/work');
    await screen.findByRole('link', { name: 'Garden shed' });
    stub.write.edit('o2', { summary: 'Garden shed and fence' });
    await act(async () => {
      document.dispatchEvent(new Event('visibilitychange'));
    });
    expect(await screen.findByRole('link', { name: 'Garden shed and fence' })).toBeInTheDocument();
  });
});

describe('an artifact larger than one read', () => {
  it('opens by range, and joins the ranges into the document', async () => {
    // Over two reads' worth, with a character of three bytes across a boundary.
    const line = 'Plan line — with a dash.\n';
    let content = '';
    while (new TextEncoder().encode(content).length < READ_LIMIT * 2 + 100) content += line;
    const big = 'b'.repeat(32);
    const stub = createWorkStub({
      items: [{ id: 'x', summary: 'Big document' }],
      artifacts: [{ id: big, itemId: 'x', filename: 'big.md', title: 'Big plan', content }],
    });
    const user = userEvent.setup();
    renderAt(stub, '/work/x');
    await user.click(await screen.findByRole('button', { name: 'Big plan' }));
    const reader = await screen.findByLabelText('Reading Big plan');
    await waitFor(() => expect(within(reader).getByText(/^Read 64\.0 KB of/)).toBeInTheDocument());
    expect(calls(stub, 'artifacts/read')).toHaveLength(1);

    await user.click(within(reader).getByRole('button', { name: 'Read more' }));
    await user.click(await within(reader).findByRole('button', { name: 'Read more' }));
    await waitFor(() => expect(within(reader).queryByRole('button', { name: 'Read more' })).toBeNull());

    const reads = calls(stub, 'artifacts/read').map((c) => c.body);
    expect(reads).toEqual([
      { id: big, revision: 1, offset: 0, limit: READ_LIMIT },
      { id: big, revision: 1, offset: READ_LIMIT, limit: READ_LIMIT },
      { id: big, revision: 1, offset: READ_LIMIT * 2, limit: READ_LIMIT },
    ]);
    expect(reader.querySelector('pre')?.textContent).toBe(content);
  });
});

describe('failures', () => {
  it('a write whose answer is lost is sent again unchanged, and happens once', async () => {
    const stub = seed();
    const deliver = stubFetch(stub);
    let lose = false;
    const fetchImpl: typeof fetch = async (input, init) => {
      const answer = await deliver(input, init);
      if (lose) {
        lose = false;
        throw new TypeError('connection reset');
      }
      return answer;
    };
    const user = userEvent.setup();
    renderAt(stub, '/work/o2', fetchImpl);
    await screen.findByRole('heading', { level: 1, name: 'Garden shed' });
    await user.click(screen.getByRole('button', { name: 'Add an update' }));
    await user.type(screen.getByLabelText('Update'), 'Foundations poured');
    lose = true;
    await user.click(screen.getByRole('button', { name: 'Add update' }));
    const notice = await screen.findByRole('alert');
    expect(notice).toHaveTextContent('It may or may not have been saved.');
    await user.click(within(notice).getByRole('button', { name: 'Send again' }));
    expect(await screen.findByText('Foundations poured')).toBeInTheDocument();
    const [a, b] = calls(stub, 'items/update').map((c) => c.body);
    expect(b).toEqual(a);
    expect(stub.read('o2').updates).toHaveLength(1);
  });

  it("the gateway's own refusal is shown in words", async () => {
    const stub = seed();
    const fetchImpl: typeof fetch = async () =>
      new Response(JSON.stringify({ gateway: { code: 'work_items_unavailable' } }), { status: 503 });
    renderAt(stub, '/work/o2', fetchImpl);
    expect(await screen.findByText(/cannot reach the work-item service/)).toBeInTheDocument();
  });

  it("today's service's refusals map to their codes", () => {
    const code = (status: number, error: string) => {
      const r = workRefusal(status, { ok: false, error });
      return r.source === 'work' ? r.code : r.source;
    };
    expect(code(409, 'Work item changed; read it again before updating')).toBe('changed');
    expect(code(409, 'Unfinished milestones; complete them before the parent')).toBe(
      'unfinished_children',
    );
    expect(code(409, 'Update request identity reused with different input')).toBe('request_reused');
    expect(code(404, 'Work item not found')).toBe('not_found');
    expect(code(400, 'Invalid work item input')).toBe('invalid');
    expect(code(401, 'Internal token required')).toBe('credential_refused');
    expect(code(503, 'Work item service unavailable')).toBe('unavailable');
  });
});
