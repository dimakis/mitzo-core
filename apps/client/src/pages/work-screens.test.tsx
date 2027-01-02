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

describe('the rows', () => {
  it('say the level and the number of children, with an arrow only where there are some', async () => {
    renderAt(seed(), '/work');
    const row = (await screen.findByRole('link', { name: 'Ship the new application' })).closest('li')!;
    expect(row).toHaveTextContent('Outcome');
    expect(row).toHaveTextContent('1 child');
    const leaf = screen.getByRole('link', { name: 'Garden shed' }).closest('li')!;
    expect(leaf).toHaveTextContent('Unclassified');
    expect(within(leaf).queryByRole('button')).toBeNull();
  });

  it('do without the level and the count from a service that does not send them', async () => {
    const stub = seed();
    const deliver = stubFetch(stub);
    const user = userEvent.setup();
    renderAt(stub, '/work', async (input, init) => {
      const answer = await deliver(input, init);
      if (!String(input).endsWith('/items/list')) return answer;
      const body = await answer.json();
      for (const item of body.items) {
        delete item.workLevel;
        delete item.childCount;
      }
      return new Response(JSON.stringify(body), { status: answer.status });
    });
    const row = (await screen.findByRole('link', { name: 'Ship the new application' })).closest('li')!;
    expect(row).not.toHaveTextContent(/Unclassified|child/);
    await user.click(within(row).getByRole('button', { name: 'Expand Ship the new application' }));
    expect(await screen.findByRole('link', { name: 'Work tab' })).toBeInTheDocument();

    // No count says nothing of children, so a row without any opens too, and says so.
    await user.click(screen.getByRole('button', { name: 'Expand Garden shed' }));
    expect(await screen.findByText('No child work yet.')).toBeInTheDocument();
  });

  it('are the same in the search, and open there', async () => {
    const stub = seed();
    const user = userEvent.setup();
    renderAt(stub, '/work');
    await user.type(await screen.findByRole('searchbox', { name: 'Search work items' }), 'port it');
    const results = await screen.findByRole('region', { name: 'Search results' });
    await user.click(await within(results).findByRole('button', { name: 'Expand Work tab' }));
    expect(await within(results).findByRole('link', { name: 'Tree and search' })).toBeInTheDocument();
    // What is open under a result is read again with it.
    stub.write.edit('s1', { summary: 'Tree, renamed' });
    await act(async () => {
      fireEvent(window, new Event('focus'));
    });
    expect(await within(results).findByRole('link', { name: 'Tree, renamed' })).toBeInTheDocument();
  });

  it('close together, and the list is read again on request', async () => {
    const stub = seed();
    const user = userEvent.setup();
    renderAt(stub, '/work');
    await user.click(await screen.findByRole('button', { name: 'Expand Ship the new application' }));
    await user.click(await screen.findByRole('button', { name: 'Expand Work tab' }));
    await screen.findByRole('link', { name: 'Tree and search' });
    stub.write.edit('s1', { summary: 'Tree, renamed' });
    await user.click(screen.getByRole('button', { name: 'Refresh work' }));
    expect(await screen.findByRole('link', { name: 'Tree, renamed' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Collapse all' }));
    expect(screen.queryByRole('link', { name: 'Work tab' })).toBeNull();
    // The row under it closed too.
    await user.click(screen.getByRole('button', { name: 'Expand Ship the new application' }));
    expect(screen.getByRole('button', { name: 'Expand Work tab' })).toBeInTheDocument();
  });
});

describe('the way back', () => {
  it('goes through the items passed, not to the parent', async () => {
    const user = userEvent.setup();
    renderAt(seed(), '/work');
    const at = (name: string) => screen.findByRole('heading', { level: 1, name });
    await user.click(await screen.findByRole('link', { name: 'Ship the new application' }));
    await at('Ship the new application');
    await user.click(await screen.findByRole('link', { name: 'Work tab' }));
    await at('Work tab');
    await user.click(await screen.findByRole('link', { name: 'Tree and search' }));
    await at('Tree and search');
    // The parent's link is a step onwards: Back undoes it.
    await user.click(screen.getByRole('link', { name: 'Work tab' }));
    await at('Work tab');
    for (const name of ['Tree and search', 'Work tab', 'Ship the new application', 'Work']) {
      await user.click(screen.getByRole('link', { name: 'Back' }));
      await at(name);
    }
  });

  it('is the tree for an item opened by its address, and the tree has what changed', async () => {
    const stub = seed();
    const user = userEvent.setup();
    renderAt(stub, '/work');
    await user.click(await screen.findByRole('button', { name: 'Expand Ship the new application' }));
    await user.click(await screen.findByRole('link', { name: 'Work tab' }));
    await screen.findByRole('heading', { level: 1, name: 'Work tab' });
    stub.write.edit('f1', { summary: 'Work page' });
    await user.click(screen.getByRole('link', { name: 'Back' }));
    expect(await screen.findByRole('link', { name: 'Work page' })).toBeInTheDocument();
  });

  it('is there while an item cannot be read', async () => {
    renderAt(seed(), '/work/gone');
    expect(await screen.findByText(/That work item does not exist/)).toBeInTheDocument();
    expect(screen.getByRole('link', { name: 'Back' })).toHaveAttribute('href', '/work');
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
    expect(await screen.findByText('No matching outcomes')).toBeInTheDocument();
  });
});

describe("an item's page", () => {
  it('shows its brief, criteria, state, children, updates and artifacts', async () => {
    const stub = seed();
    stub.write.update('f1', 'Started the port');
    renderAt(stub, '/work/f1');
    expect(await screen.findByRole('heading', { level: 1, name: 'Work tab' })).toBeInTheDocument();
    expect(screen.getByText('Port it.')).toBeInTheDocument();
    expect(screen.getByText('Feature · active')).toBeInTheDocument();
    expect(await screen.findByRole('link', { name: 'Tree and search' })).toBeInTheDocument();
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

describe("an item's views", () => {
  it('are kept for each item, and a slice with no children has no Work view', async () => {
    const user = userEvent.setup();
    renderAt(seed(), '/work/f1');
    const views = await screen.findByRole('navigation', { name: 'Item views' });
    expect(within(views).getAllByRole('button').map((b) => b.textContent)).toEqual([
      'Overview',
      'Work',
      'Materials',
    ]);
    await user.click(within(views).getByRole('button', { name: 'Work' }));
    expect(screen.queryByRole('region', { name: 'Outputs' })).toBeNull();
    await user.click(await screen.findByRole('link', { name: 'Tree and search' }));

    await screen.findByRole('heading', { level: 1, name: 'Tree and search' });
    const slice = screen.getByRole('navigation', { name: 'Item views' });
    expect(within(slice).queryByRole('button', { name: 'Work' })).toBeNull();
    expect(within(slice).getByRole('button', { name: 'Overview' })).toHaveAttribute('aria-pressed', 'true');

    await user.click(screen.getByRole('link', { name: 'Back' }));
    await screen.findByRole('heading', { level: 1, name: 'Work tab' });
    expect(screen.getByRole('button', { name: 'Work' })).toHaveAttribute('aria-pressed', 'true');
  });

  it('show a brief as formatted text, and a long one by its start', async () => {
    const long = `**Port** the page. ${'Every rule is compared. '.repeat(20)}\n\n- the last point`;
    const stub = createWorkStub({
      items: [
        { id: 'short', summary: 'Short', intent: 'Port **every** rule.' },
        { id: 'long', summary: 'Long', intent: long },
      ],
    });
    renderAt(stub, '/work/short');
    expect((await screen.findByText('every')).tagName).toBe('STRONG');

    renderAt(stub, '/work/long');
    const full = (await screen.findByText('Full brief')).closest('details')!;
    expect(screen.queryByText('the last point')).toBeNull();
    // Its start is formatted too, and ends at a word.
    expect(screen.getByText('Port').tagName).toBe('STRONG');
    expect(screen.getByText(/compared\. Every.*…$/).textContent!.length).toBeLessThanOrEqual(321);
    full.open = true;
    fireEvent(full, new Event('toggle'));
    expect((await screen.findByText('the last point')).tagName).toBe('LI');
  });

  it('list a document with its file, revision and size', async () => {
    renderAt(seed(), '/work/s1');
    const outputs = await screen.findByRole('region', { name: 'Outputs' });
    expect(await within(outputs).findByText('1 saved file')).toBeInTheDocument();
    expect(within(outputs).getByText('plan.md')).toBeInTheDocument();
    expect(within(outputs).getByText('Revision 1 · 13 bytes')).toBeInTheDocument();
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
    const bytes = new TextEncoder().encode(line).length;
    const content = line.repeat(Math.ceil((READ_LIMIT * 2 + 100) / bytes));
    const big = 'b'.repeat(32);
    const stub = createWorkStub({
      items: [{ id: 'x', summary: 'Big document' }],
      artifacts: [{ id: big, itemId: 'x', filename: 'big.txt', title: 'Big plan', content }],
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

  it('draws Markdown as formatted text, and closes', async () => {
    const stub = createWorkStub({
      items: [{ id: 'x', summary: 'One document' }],
      artifacts: [
        { id: 'c'.repeat(32), itemId: 'x', filename: 'plan.md', title: 'The plan', content: '# Steps\n\n1. First' },
      ],
    });
    const user = userEvent.setup();
    renderAt(stub, '/work/x');
    await user.click(await screen.findByRole('button', { name: 'The plan' }));
    const reader = await screen.findByLabelText('Reading The plan');
    expect(await within(reader).findByRole('heading', { name: 'Steps' })).toBeInTheDocument();

    await user.click(within(reader).getByRole('button', { name: 'Close' }));
    expect(screen.queryByLabelText('Reading The plan')).toBeNull();

    // Closed is not forgotten: it opens again from its start.
    await user.click(screen.getByRole('button', { name: 'The plan' }));
    expect(await screen.findByRole('heading', { name: 'Steps' })).toBeInTheDocument();
    expect(calls(stub, 'artifacts/read')).toHaveLength(2);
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

describe('reads and writes in order (review fixes)', () => {
  it('a read on return while the form is open does not carry the draft onto the new revision', async () => {
    const stub = seed();
    const user = userEvent.setup();
    renderAt(stub, '/work/s1');
    await screen.findByRole('heading', { level: 1, name: 'Tree and search' });
    const opened = stub.read('s1').revision;
    await user.click(screen.getByRole('button', { name: 'Edit the brief' }));
    const form = screen.getByRole('form', { name: 'Edit the brief' });
    await user.clear(within(form).getByLabelText('Title'));
    await user.type(within(form).getByLabelText('Title'), 'Tree, search and filters');
    await user.type(within(form).getByLabelText('Note for the record'), 'Broader');

    // Another writer changes the title, and the owner switches apps and back.
    stub.write.edit('s1', { summary: 'Tree and full-text search' });
    const theirs = stub.read('s1');
    await act(async () => {
      fireEvent(window, new Event('focus'));
    });
    expect(
      await screen.findByRole('heading', { level: 1, name: 'Tree and full-text search' }),
    ).toBeInTheDocument();

    await user.click(within(form).getByRole('button', { name: 'Save' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('Nothing was written.');
    expect(stub.read('s1')).toEqual(theirs);
    const sent = calls(stub, 'items/edit').at(-1)?.body as Record<string, string>;
    expect(sent.expectedRevision).toBe(opened);
  });

  it("an older read never replaces the owner's newer write", async () => {
    const stub = seed();
    const deliver = stubFetch(stub);
    const held: Array<() => void> = [];
    let holdNextRead = false;
    const fetchImpl: typeof fetch = async (input, init) => {
      if (holdNextRead && String(input).endsWith('/items/get')) {
        holdNextRead = false;
        // Answered now, before the write; delivered after it.
        const answer = await deliver(input, init);
        await new Promise<void>((release) => held.push(release));
        return answer;
      }
      return deliver(input, init);
    };
    const user = userEvent.setup();
    renderAt(stub, '/work/o2', fetchImpl);
    await screen.findByRole('heading', { level: 1, name: 'Garden shed' });
    await user.click(screen.getByRole('button', { name: 'Add an update' }));
    await user.type(screen.getByLabelText('Update'), 'Roof is on');
    holdNextRead = true;
    await act(async () => {
      fireEvent(window, new Event('focus'));
    });
    await waitFor(() => expect(held).toHaveLength(1));
    await user.click(screen.getByRole('button', { name: 'Add update' }));
    const updates = await screen.findByRole('list', { name: 'Updates' });
    expect(within(updates).getByText('Roof is on')).toBeInTheDocument();

    await act(async () => {
      held[0]();
      await new Promise((r) => setTimeout(r, 20));
    });
    expect(
      within(screen.getByRole('list', { name: 'Updates' })).getByText('Roof is on'),
    ).toBeInTheDocument();
    expect(screen.queryByText(/Changed elsewhere/)).toBeNull();
  });
});

describe('what a return to the page reads (review fixes)', () => {
  it("an item's page reads only that item, its documents and its child work", async () => {
    const stub = seed();
    const user = userEvent.setup();
    renderAt(stub, '/work');
    await user.click(await screen.findByRole('link', { name: 'Garden shed' }));
    await screen.findByRole('heading', { level: 1, name: 'Garden shed' });
    await user.click(screen.getByRole('link', { name: 'Back' }));
    await user.click(await screen.findByRole('link', { name: 'Ship the new application' }));
    await screen.findByRole('heading', { level: 1, name: 'Ship the new application' });
    const before = stub.calls.length;
    await act(async () => {
      fireEvent(window, new Event('focus'));
      await new Promise((r) => setTimeout(r, 20));
    });
    expect(
      stub.calls.slice(before).map((c) => [c.op, (c.body as { itemId: string }).itemId]),
    ).toEqual([
      ['items/get', 'o1'],
      ['artifacts/find', 'o1'],
      ['items/list', undefined],
    ]);
    expect(stub.calls.at(-1)?.body).toEqual({ parentId: 'o1', limit: 100 });
  });

  it('the tree reads only the levels on screen', async () => {
    const stub = seed();
    const user = userEvent.setup();
    renderAt(stub, '/work');
    await user.click(await screen.findByRole('button', { name: 'Expand Ship the new application' }));
    await user.click(await screen.findByRole('button', { name: 'Expand Work tab' }));
    await screen.findByRole('link', { name: 'Tree and search' });
    // Work tab stays expanded, but under a collapsed row it is not on screen.
    await user.click(screen.getByRole('button', { name: 'Collapse Ship the new application' }));
    const before = stub.calls.length;
    await act(async () => {
      fireEvent(window, new Event('focus'));
      await new Promise((r) => setTimeout(r, 20));
    });
    expect(stub.calls.slice(before)).toEqual([
      { op: 'items/list', body: { parentId: null, limit: 100 } },
    ]);
  });

  it('rows loaded with "Show more" stay when the tab comes back into view', async () => {
    const items = Array.from({ length: 150 }, (_, i) => ({
      id: `n${String(i).padStart(3, '0')}`,
      summary: `Item ${i}`,
    }));
    const stub = createWorkStub({ items });
    const user = userEvent.setup();
    renderAt(stub, '/work');
    await screen.findByRole('link', { name: 'Item 99' });
    await user.click(screen.getByRole('button', { name: 'Show more' }));
    await screen.findByRole('link', { name: 'Item 149' });
    stub.write.edit('n149', { summary: 'Item 149, renamed' });
    await act(async () => {
      fireEvent(window, new Event('focus'));
      await new Promise((r) => setTimeout(r, 20));
    });
    expect(await screen.findByRole('link', { name: 'Item 149, renamed' })).toBeInTheDocument();
    expect(screen.getByRole('link', { name: 'Item 0' })).toBeInTheDocument();
    expect(within(screen.getByRole('list', { name: 'Work items' })).getAllByRole('link')).toHaveLength(150);
  });

  it("a document another writer saves appears on the item's page", async () => {
    const stub = seed();
    renderAt(stub, '/work/o2');
    expect(await screen.findByText('No saved outputs yet.')).toBeInTheDocument();
    stub.write.saveArtifact({
      id: 'c'.repeat(32),
      itemId: 'o2',
      filename: 'shed.md',
      title: 'Shed plan',
      content: 'Timber first.',
    });
    await act(async () => {
      document.dispatchEvent(new Event('visibilitychange'));
    });
    expect(await screen.findByRole('button', { name: 'Shed plan' })).toBeInTheDocument();
  });
});

describe('an artifact whose revision changes (review fixes)', () => {
  const id = 'b'.repeat(32);
  function bigStub() {
    let content = '';
    while (content.length < READ_LIMIT * 2) content += 'A line of the plan.\n';
    return createWorkStub({
      items: [{ id: 'x', summary: 'Big document' }],
      artifacts: [{ id, itemId: 'x', filename: 'big.txt', title: 'Big plan', content }],
    });
  }

  it('a newer revision does not interrupt reading the one opened', async () => {
    const stub = bigStub();
    const user = userEvent.setup();
    renderAt(stub, '/work/x');
    await user.click(await screen.findByRole('button', { name: 'Big plan' }));
    const reader = await screen.findByLabelText('Reading Big plan');
    await within(reader).findByRole('button', { name: 'Read more' });
    stub.write.saveArtifact({ id, itemId: 'x', filename: 'big.txt', title: 'Big plan', content: 'v2' });
    await user.click(within(reader).getByRole('button', { name: 'Read more' }));
    await waitFor(() => expect(calls(stub, 'artifacts/read')).toHaveLength(2));
    expect(within(reader).queryByRole('alert')).toBeNull();
    expect((calls(stub, 'artifacts/read')[1].body as { revision: number }).revision).toBe(1);
  });

  it('reopening at a newer revision drops a range still on its way from the older one', async () => {
    const stub = bigStub();
    const deliver = stubFetch(stub);
    const held: Array<() => void> = [];
    let holdNextRange = false;
    const fetchImpl: typeof fetch = async (input, init) => {
      if (holdNextRange && String(input).endsWith('/artifacts/read')) {
        holdNextRange = false;
        const answer = await deliver(input, init);
        await new Promise<void>((release) => held.push(release));
        return answer;
      }
      return deliver(input, init);
    };
    const user = userEvent.setup();
    renderAt(stub, '/work/x', fetchImpl);
    await user.click(await screen.findByRole('button', { name: 'Big plan' }));
    const reader = await screen.findByLabelText('Reading Big plan');
    await within(reader).findByRole('button', { name: 'Read more' });
    holdNextRange = true;
    await user.click(within(reader).getByRole('button', { name: 'Read more' }));
    await waitFor(() => expect(held).toHaveLength(1));

    // A newer revision is saved; the list shows it on return, and the owner opens it.
    stub.write.saveArtifact({ id, itemId: 'x', filename: 'big.txt', title: 'Big plan', content: 'Version two.' });
    await act(async () => {
      fireEvent(window, new Event('focus'));
      await new Promise((r) => setTimeout(r, 20));
    });
    await user.click(screen.getByRole('button', { name: 'Big plan' }));
    await waitFor(() => expect(reader.querySelector('pre')?.textContent).toBe('Version two.'));

    await act(async () => {
      held[0]();
      await new Promise((r) => setTimeout(r, 20));
    });
    expect(reader.querySelector('pre')?.textContent).toBe('Version two.');
    expect(within(reader).getByText(/revision 2/)).toBeInTheDocument();
    expect(within(reader).queryByRole('button', { name: 'Read more' })).toBeNull();
  });

  it('a removed document is named as such, not as a missing item, and the list is read again', async () => {
    const stub = bigStub();
    const user = userEvent.setup();
    renderAt(stub, '/work/x');
    await user.click(await screen.findByRole('button', { name: 'Big plan' }));
    const reader = await screen.findByLabelText('Reading Big plan');
    await within(reader).findByRole('button', { name: 'Read more' });
    const finds = calls(stub, 'artifacts/find').length;
    stub.write.removeArtifact(id);
    await user.click(within(reader).getByRole('button', { name: 'Read more' }));
    expect(
      await screen.findByText(/This revision of the document is no longer there/),
    ).toBeInTheDocument();
    expect(screen.queryByText(/That work item does not exist/)).toBeNull();
    await waitFor(() => expect(calls(stub, 'artifacts/find').length).toBe(finds + 1));
  });
});
