// The Needs-you tab end to end through the client: the real app, stores and
// gateway client, with only the gateway's HTTP answers and its event stream
// played by the test.

import { act, cleanup, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { EMPTY_CHATS } from '../data/chat/model';
import { useChat } from '../data/chat/store';
import {
  CHAT_RESET,
  FakeOutbox,
  FakeSource,
  proposed,
  script,
  TURN_1,
  waitingSession,
  type Wire,
} from '../data/chat/test-fixtures';
import type { NeedsYouView } from '../data/gateway';
import { useNeedsYou } from '../data/needs-you/store';
import {
  approvalItem,
  budgetItem,
  recoveryHoldItem,
  storageItem,
  viewOf,
} from '../data/needs-you/test-fixtures';
import { useSession } from '../data/store';

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });

let commands: { command: Record<string, unknown> }[];
let reads: string[];
let list: NeedsYouView;
let readsFail: boolean;
/** While set, reads of the list wait for it. */
let holdReads: Promise<void> | null;
/** The kernel's answer to every command, when set; admitted otherwise. */
let refuseCommands: string | null;
/** The gateway's list answer as sent, when set: for malformed answers. */
let rawList: unknown;

/** The gateway's outbox and holds. */
let outbox: FakeOutbox;

beforeEach(() => {
  commands = [];
  reads = [];
  list = viewOf([]);
  readsFail = false;
  holdReads = null;
  refuseCommands = null;
  rawList = undefined;
  outbox = new FakeOutbox();
  vi.stubGlobal('EventSource', FakeSource);
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      if (url === '/api/me') {
        return json(200, {
          device: 'iPhone',
          expires_at: 1_900_000_000_000,
          kernel: { state: 'connected', owner: 'o1', generation: 3 },
        });
      }
      if (url === '/api/sessions') {
        // The chat list's read: no sessions yet, followed from the start.
        return json(200, { result: { cursor: 'start', sessions: [] } });
      }
      if (url.startsWith('/api/needs-you')) {
        reads.push(url);
        if (readsFail) return json(503, { gateway: { code: 'kernel_unreachable' } });
        if (holdReads) await holdReads;
        return json(200, { needs_you: rawList ?? list });
      }
      if (url === '/api/command') {
        commands.push(JSON.parse(String(init?.body)));
        if (refuseCommands) return json(409, { refused: { code: refuseCommands } });
        return json(200, { result: { answer: 'admitted', receipt: { command: 'c', step: 1 } } });
      }
      const routed = outbox.route(url, init);
      if (routed) return json(routed.status, routed.body);
      return json(404, {});
    }),
  );
});

beforeAll(async () => {
  await Promise.all([
    import('./Today'),
    import('./NeedsYou'),
    import('./Chats'),
    import('./Chat'),
  ]);
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  FakeSource.opened = [];
  useChat.setState({
    ...EMPTY_CHATS,
    ...CHAT_RESET,
  });
  useSession.setState({ auth: { state: 'checking' }, kernel: null });
  useNeedsYou.setState({ view: null, failure: null });
  window.history.pushState({}, '', '/');
});

async function open(path: string, events: Wire[]) {
  window.history.pushState({}, '', path);
  render(<App />);
  await vi.waitFor(() => expect(FakeSource.opened).toHaveLength(1));
  await act(async () => {
    FakeSource.latest().send(...events);
    await new Promise((r) => setTimeout(r, 30));
  });
}

/** A window `px` wide, and a way to change it. */
function windowOf(px: number) {
  let width = px;
  const heard = new Set<() => void>();
  vi.stubGlobal('matchMedia', (query: string) => ({
    get matches() {
      const min = /min-width: (\d+)px/.exec(query);
      return min !== null && width >= Number(min[1]);
    },
    addEventListener: (_: string, h: () => void) => heard.add(h),
    removeEventListener: (_: string, h: () => void) => heard.delete(h),
  }));
  return (to: number) =>
    act(() => {
      width = to;
      heard.forEach((h) => h());
    });
}

const row = (name: RegExp) => screen.findByRole('button', { name });
const openRow = async (name: RegExp) => userEvent.click(await row(name));
const details = () => screen.findByRole('region', { name: 'Inbox details' });
const APPROVAL = /is waiting for your approval/;

describe('the needs-you tab', () => {
  it('lists blocking items first, with their chat, and the count equals the list', async () => {
    // As the gateway might send them: the page puts what blocks an agent first.
    list = viewOf([storageItem(), approvalItem(), budgetItem()]);
    await open('/needs-you', waitingSession(script()));
    await row(APPROVAL);
    const rows = screen.getAllByRole('listitem');
    expect(rows).toHaveLength(3);
    expect(screen.getByText('3 items')).toBeVisible();
    // The heading has the count too.
    expect(screen.getByRole('heading', { level: 1 })).toHaveTextContent('Inbox3');
    const tab = screen.getByRole('link', { name: /^Inbox/ });
    expect(within(tab).getByLabelText('3 waiting')).toHaveTextContent('3');
    // Named by its chat, from the chat stream.
    expect(rows[0]).toHaveTextContent('Bash is waiting for your approval.');
    expect(rows[0]).toHaveTextContent('List the files');
    expect(rows[0]).toHaveTextContent('Blocking an agent');
    expect(rows[1]).toHaveTextContent('Chat 2');
    expect(rows[1]).toHaveTextContent('Blocking an agent');
    expect(rows[2]).toHaveTextContent('The kernel’s store is 90% full.');
    expect(rows[2]).toHaveTextContent('Nothing blocked');
    // What resolves it is in the open item.
    await openRow(/store is 90% full/);
    expect(await details()).toHaveTextContent('Raise the store’s bound on the machine.');
  });

  it('reads the list again as of each cursor the stream reaches', async () => {
    const s = script();
    await open('/needs-you', waitingSession(s));
    await vi.waitFor(() => expect(reads.at(-1)).toBe('/api/needs-you?after=c1.6.0'));
    list = viewOf([], 'c1.7.0');
    await act(async () => {
      FakeSource.latest().send(s.ev('op.dispatching', { op: 'g1.1', policy_revision: 1, target: { instance: 1 } }));
      await new Promise((r) => setTimeout(r, 30));
    });
    await vi.waitFor(() => expect(reads.at(-1)).toBe('/api/needs-you?after=c1.7.0'));
    expect(await screen.findByRole('heading', { name: 'You’re all caught up' })).toBeVisible();
  });

  it('only a read that answered, of every source, says the owner is all caught up', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const caughtUp = () => screen.queryByRole('heading', { name: 'You’re all caught up' });
    // Not before the first read answers.
    let release: () => void = () => {};
    holdReads = new Promise((r) => (release = r));
    await open('/needs-you', []);
    expect(await screen.findByText('Loading Inbox…')).toBeVisible();
    expect(caughtUp()).toBeNull();
    // Not when a source could not be checked.
    list = viewOf([], 'c1.1.0', 'couldnt_check', 'kernel_unreachable');
    await act(async () => release());
    expect(await screen.findByText(/Couldn’t check the kernel/)).toBeVisible();
    expect(screen.getByText('Nothing was waiting when the Inbox was last checked.')).toBeVisible();
    expect(caughtUp()).toBeNull();
    // Not over a list from before a read that failed, until one answers.
    list = viewOf([]);
    readsFail = true;
    await act(async () => useNeedsYou.getState().refresh());
    const alert = await screen.findByRole('alert');
    expect(caughtUp()).toBeNull();
    readsFail = false;
    await userEvent.click(within(alert).getByRole('button', { name: 'Retry' }));
    await vi.waitFor(() => expect(caughtUp()).toBeVisible());
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('a source that could not be checked says so by name and keeps its items', async () => {
    list = viewOf([approvalItem()], 'c1.6.0', 'couldnt_check', 'kernel_unreachable');
    await open('/needs-you', waitingSession(script()));
    const status = await screen.findByText(/Couldn’t check the kernel/);
    expect(status).toHaveTextContent('Showing what it said last.');
    expect(screen.getAllByRole('listitem')).toHaveLength(1);
  });

  it('no page but a chat’s or a run’s offers Approve, whatever the item', async () => {
    list = viewOf([approvalItem(), { ...approvalItem('2'), kind: 'from_the_future' }]);
    for (const path of ['/', '/needs-you', '/needs-you?item=approval_waiting%3A1%3Ag1.1', '/chats']) {
      FakeSource.opened = [];
      await open(path, waitingSession(script()));
      await screen.findByRole('link', { name: /^Inbox.*2 waiting/ });
      if (path === '/') {
        for (const row of await screen.findAllByRole('button', { expanded: false })) {
          await userEvent.click(row);
          expect(screen.getByRole('link', { name: 'Review request' })).toBeInTheDocument();
          expect(screen.queryByRole('button', { name: /approve/i })).toBeNull();
        }
      } else if (path === '/needs-you') {
        for (const name of [APPROVAL, /does not know \(from_the_future\)/]) {
          await openRow(name);
          expect(await screen.findByRole('link', { name: 'Review request' })).toBeInTheDocument();
          expect(screen.queryByRole('button', { name: /^(approve|allow)/i })).toBeNull();
          await openRow(/Back to Inbox/);
        }
      } else if (path !== '/chats') {
        expect(await screen.findByRole('link', { name: 'Review request' })).toBeInTheDocument();
      }
      expect(screen.queryByRole('button', { name: /^(approve|allow)/i })).toBeNull();
      cleanup();
    }
  });

  it('“Review request” opens the chat at that request, not at the oldest', async () => {
    const s = script();
    const log = [
      ...waitingSession(s),
      s.ev('op.proposed', proposed('g1.2', TURN_1, 'Bash', { command: 'rm -r build' })),
      s.ev('op.awaiting_approval', { op: 'g1.2', approval: '2', expires_at: 1_797_000_000_000, shown: [] }),
    ];
    list = viewOf([approvalItem(), approvalItem('1', 'g1.2', '2')]);
    await open('/needs-you', log);
    await userEvent.click((await screen.findAllByRole('button', { name: APPROVAL }))[1]);
    await userEvent.click(await screen.findByRole('link', { name: 'Review request' }));
    await vi.waitFor(() => expect(FakeSource.opened).toHaveLength(2));
    await act(async () => {
      FakeSource.latest().send(...log);
      await new Promise((r) => setTimeout(r, 30));
    });
    const card = await screen.findByRole('region', { name: 'Approval required' });
    expect(card).toHaveTextContent('1 of 2');
    expect(card).toHaveTextContent('rm -r build');
    expect(card).toHaveFocus();
    await userEvent.click(within(card).getByRole('button', { name: 'Approve' }));
    await vi.waitFor(() =>
      expect(commands.map((c) => c.command)).toEqual([
        { method: 'op.approve', session: '1', op: 'g1.2', approval: '2' },
      ]),
    );
  });

  it('rejecting sends the item’s command, under the chat card’s key', async () => {
    list = viewOf([approvalItem()]);
    refuseCommands = 'stale';
    await open('/needs-you', waitingSession(script()));
    await openRow(APPROVAL);
    await userEvent.click(await screen.findByRole('button', { name: 'Reject' }));
    await vi.waitFor(() => expect(commands).toHaveLength(1));
    expect(commands[0].command).toEqual({
      method: 'op.reject',
      session: '1',
      op: 'g1.1',
      approval: '1',
    });
    // The outcome is the chat card's: one key, so both show the same.
    await vi.waitFor(() =>
      expect(useChat.getState().actions['op:1:g1.1']).toEqual({
        state: 'refused',
        refusal: { source: 'command', code: 'stale' },
      }),
    );
    expect(Object.keys(useChat.getState().actions)).toEqual(['op:1:g1.1']);
  });

  it('a first read that fails says there is no list yet', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    rawList = { sources: [], items: [{ id: 'x' }] };
    await open('/needs-you', []);
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('There is no list to show yet');
    expect(alert).not.toHaveTextContent('Showing the last list');
  });

  it('a malformed answer is refused, and the page stays up', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    rawList = {
      sources: viewOf([]).sources,
      items: [{ ...approvalItem(), resolve: [{ by: 'command' }] }],
    };
    await open('/needs-you', []);
    expect(await screen.findByRole('alert')).toHaveTextContent('Couldn’t check the gateway');
    expect(screen.getByRole('heading', { name: 'Inbox' })).toBeVisible();
    expect(screen.queryAllByRole('listitem')).toHaveLength(0);
  });

  it('a command that needs a value sends the owner’s value', async () => {
    list = viewOf([budgetItem()]);
    await open('/needs-you', []);
    await openRow(/has spent its budget/);
    const input = await screen.findByLabelText('Set the budget: requests');
    // The number the owner has to go above is in front of them.
    expect(
      screen.getByText('This chat has spent its budget. Budget: 10 model requests, 10 used.'),
    ).toBeVisible();
    const button = screen.getByRole('button', { name: 'Set the budget' });
    expect(button).toBeDisabled();
    await userEvent.type(input, '50');
    await userEvent.click(button);
    await vi.waitFor(() => expect(commands).toHaveLength(1));
    expect(commands[0].command).toEqual({
      method: 'budget.set_session',
      session: '2',
      expect: 4,
      value: 50,
    });
  });

  it('a notification’s route opens its item; one already answered says so', async () => {
    list = viewOf([approvalItem(), storageItem()]);
    await open(`/needs-you?item=${encodeURIComponent('approval_waiting:1:g1.1')}`, []);
    const item = await details();
    expect(await within(item).findByRole('heading', { name: APPROVAL })).toBeVisible();
    expect(within(item).getByRole('link', { name: 'Review request' })).toHaveAttribute(
      'href',
      '/chats/1?approval=g1.1',
    );
    expect(within(item).getByRole('link', { name: 'Open session' })).toHaveAttribute(
      'href',
      '/chats/1',
    );
    expect(within(item).getByText(/^Expires /)).toBeVisible();
    cleanup();
    FakeSource.opened = [];
    useNeedsYou.setState({ view: null, failure: null });
    list = viewOf([storageItem()]);
    await open(`/needs-you?item=${encodeURIComponent('approval_waiting:1:g1.1')}`, []);
    expect(await screen.findByText('That item no longer needs you')).toBeVisible();
    expect(screen.getByText('It was answered or resolved.')).toBeVisible();
    // The way back is to the list, with what still waits.
    await openRow(/Back to Inbox/);
    await row(/store is 90% full/);
  });

  it('opening an item over an out-of-date list reads again before saying it has gone', async () => {
    // The list held from before the notification, without the new item.
    useNeedsYou.setState({ view: viewOf([storageItem()], 'c1.1.0') });
    list = viewOf([approvalItem(), storageItem()]);
    const before = reads.length;
    await open(`/needs-you?item=${encodeURIComponent('approval_waiting:1:g1.1')}`, []);
    expect(screen.queryByText(/no longer needs you/)).toBeNull();
    expect(await within(await details()).findByRole('heading', { name: APPROVAL })).toBeVisible();
    expect(reads.length).toBeGreaterThan(before);
    expect(screen.queryByText(/no longer needs you/)).toBeNull();
  });

  it('opening a second item never shows the first item’s check as its own', async () => {
    list = viewOf([approvalItem(), storageItem()]);
    await open(`/needs-you?item=${encodeURIComponent('approval_waiting:1:g1.1')}`, []);
    await within(await details()).findByRole('heading', { name: APPROVAL });
    // Every change to the page from here on is watched, so that even one
    // render of the false message is seen.
    let shown = false;
    // Each record's own nodes are read, not the page as it is when the
    // observer runs: a message added and removed again before then counts.
    const watch = new MutationObserver((records) => {
      for (const r of records) {
        const nodes = r.type === 'characterData' ? [r.target] : [...r.addedNodes];
        if (nodes.some((n) => n.textContent?.includes('no longer needs you'))) shown = true;
      }
    });
    watch.observe(document.body, { childList: true, subtree: true, characterData: true });
    let release: () => void = () => {};
    holdReads = new Promise((r) => (release = r));
    // Another notification is tapped, for an item the held list lacks.
    await act(async () => {
      window.history.pushState({}, '', `/needs-you?item=${encodeURIComponent('approval_waiting:2:g1.5')}`);
      window.dispatchEvent(new PopStateEvent('popstate'));
      await new Promise((r) => setTimeout(r, 30));
    });
    expect(screen.getByText('Checking that item…')).toBeVisible();
    watch.disconnect();
    // Not once, before its own read answered.
    expect(shown).toBe(false);
    await act(async () => {
      release();
      await new Promise((r) => setTimeout(r, 30));
    });
    // Its own read has answered now, and it is not in the list.
    expect(await screen.findByText('That item no longer needs you')).toBeVisible();
  });

  it('while the list cannot be read, an item not in it is not called gone', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    useNeedsYou.setState({ view: viewOf([storageItem()], 'c1.1.0') });
    readsFail = true;
    await open(`/needs-you?item=${encodeURIComponent('approval_waiting:1:g1.1')}`, []);
    expect(await screen.findByText(/Couldn’t check the gateway/)).toBeVisible();
    expect(screen.getByText('Checking that item…')).toBeVisible();
    expect(screen.queryByText(/no longer needs you/)).toBeNull();
  });

  it('on a phone an open item takes the list’s place, and going back returns to its row', async () => {
    list = viewOf([approvalItem(), budgetItem(), storageItem()]);
    await open('/needs-you', []);
    (await row(APPROVAL)).closest<HTMLElement>('.inbox-scroll')!.scrollTop = 120;
    await openRow(/has spent its budget/);
    const back = await row(/Back to Inbox/);
    expect(back).toHaveFocus();
    expect(screen.queryByRole('listitem')).toBeNull();
    expect(screen.queryByRole('searchbox')).toBeNull();
    await userEvent.click(back);
    const again = await row(/has spent its budget/);
    expect(again).toHaveFocus();
    expect(again.closest('.inbox-scroll')!.scrollTop).toBe(120);
    expect(screen.queryByRole('region', { name: 'Inbox details' })).toBeNull();
  });

  it('“Back to Inbox” goes back, so the way out of the Inbox is one step', async () => {
    const resizeTo = windowOf(390);
    list = viewOf([approvalItem(), budgetItem()]);
    window.history.pushState({}, '', '/chats');
    await open('/needs-you', []);
    const entries = window.history.length;
    for (const name of [APPROVAL, /has spent its budget/]) {
      await openRow(name);
      await openRow(/Back to Inbox/);
      await row(APPROVAL);
      expect(window.location.search).toBe('');
    }
    // One item after another beside the list is still one step from it.
    resizeTo(1280);
    await openRow(APPROVAL);
    await openRow(/has spent its budget/);
    resizeTo(390);
    await openRow(/Back to Inbox/);
    await row(APPROVAL);
    expect(window.history.length).toBe(entries + 1);
    act(() => window.history.back());
    await vi.waitFor(() => expect(window.location.pathname).toBe('/chats'));
  });

  it('going back keeps the filters chosen beside the open item', async () => {
    const resizeTo = windowOf(1280);
    list = viewOf([approvalItem(), storageItem()]);
    await open('/needs-you', []);
    await openRow(APPROVAL);
    await openRow(/^Filters$/);
    await userEvent.selectOptions(screen.getByRole('combobox', { name: 'Status' }), 'Nothing blocked');
    resizeTo(390);
    await openRow(/Back to Inbox/);
    await row(/store is 90% full/);
    expect(window.location.search).toBe('?status=decision');
    expect(screen.getAllByRole('listitem')).toHaveLength(1);
  });

  it('opening a listed item reads nothing, and the next list without it says it has gone', async () => {
    list = viewOf([approvalItem(), storageItem()]);
    await open('/needs-you', []);
    await row(APPROVAL);
    const before = reads.length;
    await openRow(APPROVAL);
    await within(await details()).findByRole('heading', { name: APPROVAL });
    expect(reads).toHaveLength(before);
    list = viewOf([storageItem()]);
    await act(async () => useNeedsYou.getState().refresh());
    expect(await screen.findByText('That item no longer needs you')).toBeVisible();
    expect(reads).toHaveLength(before + 1);
  });

  it('a wide window has the list and the open item side by side', async () => {
    const resizeTo = windowOf(1280);
    list = viewOf([approvalItem(), budgetItem()]);
    await open('/needs-you', []);
    expect(await details()).toHaveTextContent('Select an item');
    await openRow(/has spent its budget/);
    expect(await screen.findByRole('button', { current: true })).toHaveAccessibleName(
      /has spent its budget/,
    );
    expect(screen.getAllByRole('listitem')).toHaveLength(2);
    expect(screen.queryByRole('button', { name: /Back to Inbox/ })).toBeNull();
    // Made narrower, it keeps a half-written value.
    await userEvent.type(screen.getByLabelText('Set the budget: requests'), '5');
    resizeTo(390);
    expect(await row(/Back to Inbox/)).toBeVisible();
    expect(screen.queryByRole('listitem')).toBeNull();
    expect(screen.getByLabelText('Set the budget: requests')).toHaveValue(5);
    expect(screen.getByLabelText('Set the budget: requests')).toHaveFocus();
    // Another item starts empty.
    resizeTo(1280);
    await openRow(APPROVAL);
    expect(await within(await details()).findByRole('button', { name: 'Reject' })).toBeVisible();
  });

  it('search and filters narrow the list and never the count, and say so', async () => {
    const old = { ...recoveryHoldItem('3'), since: Date.now() - 20 * 86_400_000 };
    list = viewOf([
      { ...approvalItem(), since: Date.now() },
      { ...budgetItem(), since: Date.now() - 3 * 86_400_000 },
      old,
      { ...storageItem(), since: Date.now() - 60 * 86_400_000 },
    ]);
    await open('/needs-you', waitingSession(script()));
    const rows = () => screen.queryAllByRole('listitem').length;
    const box = await screen.findByRole('searchbox', { name: 'Search your inbox' });
    // By the name of its chat, whatever the case.
    await userEvent.type(box, 'LIST the');
    await vi.waitFor(() => expect(rows()).toBe(1));
    expect(box).toHaveValue('LIST the');
    expect(screen.getByText('1 of 4 items')).toBeVisible();
    expect(screen.getByRole('heading', { level: 1 })).toHaveTextContent('Inbox4');
    await userEvent.type(box, ' nothing');
    expect(await screen.findByRole('heading', { name: 'No matches' })).toBeVisible();
    expect(screen.queryByText('You’re all caught up')).toBeNull();
    await userEvent.clear(box);
    await vi.waitFor(() => expect(rows()).toBe(4));

    await openRow(/^Filters$/);
    const pick = (label: string, option: string) =>
      userEvent.selectOptions(screen.getByRole('combobox', { name: label }), option);
    for (const [label, option, left] of [
      ['Source', 'List the files', 1],
      ['Source', 'Mitzo', 1],
      ['Type', 'Recovery hold', 1],
      ['Status', 'Blocking an agent', 2],
      ['Status', 'Nothing blocked', 2],
      ['Date', 'Today', 1],
      ['Date', 'Last week', 2],
      ['Date', 'Last month', 3],
    ] as const) {
      await pick(label, option);
      await vi.waitFor(() => expect(rows()).toBe(left));
      await openRow(new RegExp(`^Remove filter: ${option}$`));
      await vi.waitFor(() => expect(rows()).toBe(4));
    }
    // Two at once, and a notification's item is open whatever the filters are.
    await pick('Status', 'Blocking an agent');
    await pick('Date', 'Today');
    await vi.waitFor(() => expect(rows()).toBe(1));
    expect(window.location.search).toBe('?status=blocking&age=today');
    // The filters are still there on the way back.
    await openRow(APPROVAL);
    await openRow(/Back to Inbox/);
    await vi.waitFor(() => expect(rows()).toBe(1));
  });

  it('a filter on what has since been resolved shows as applied, and can be removed', async () => {
    list = viewOf([storageItem()]);
    await open('/needs-you?source=9', []);
    expect(await screen.findByRole('heading', { name: 'No matches' })).toBeVisible();
    await openRow(/^Remove filter: Source: nothing waiting$/);
    await row(/store is 90% full/);
  });

  it('a filtered list still opens a notification’s item', async () => {
    list = viewOf([approvalItem(), storageItem()]);
    await open(
      `/needs-you?status=decision&item=${encodeURIComponent('approval_waiting:1:g1.1')}`,
      [],
    );
    expect(await within(await details()).findByRole('heading', { name: APPROVAL })).toBeVisible();
  });

  it('the chat list shows the same count on its tab', async () => {
    list = viewOf([approvalItem(), storageItem()]);
    await open('/chats', waitingSession(script()));
    const tab = await screen.findByRole('link', { name: /^Inbox/ });
    await vi.waitFor(() => expect(within(tab).getByLabelText('2 waiting')).toHaveTextContent('2'));
  });
});
