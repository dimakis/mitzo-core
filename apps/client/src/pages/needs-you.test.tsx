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
import { approvalItem, budgetItem, storageItem, viewOf } from '../data/needs-you/test-fixtures';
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

describe('the needs-you tab', () => {
  it('lists blocking items first, with their chat, and the count equals the list', async () => {
    list = viewOf([approvalItem(), budgetItem(), storageItem()]);
    await open('/needs-you', waitingSession(script()));
    const blocking = await screen.findByRole('region', { name: 'Blocking an agent' });
    const decision = screen.getByRole('region', { name: 'Your decision, nothing blocked' });
    const rows = [
      ...within(blocking).getAllByRole('listitem'),
      ...within(decision).getAllByRole('listitem'),
    ];
    expect(rows).toHaveLength(3);
    // The heading has the count too.
    expect(screen.getByRole('heading', { level: 1 })).toHaveTextContent('Inbox3');
    const tab = screen.getByRole('link', { name: /^Inbox/ });
    expect(within(tab).getByLabelText('3 waiting')).toHaveTextContent('3');
    // Named by its chat, from the chat stream.
    expect(within(rows[0]).getByRole('link', { name: 'List the files' })).toBeInTheDocument();
    expect(rows[0]).toHaveTextContent('Bash is waiting for your approval.');
    expect(within(rows[1]).getByRole('link', { name: 'Chat 2' })).toBeInTheDocument();
    expect(rows[2]).toHaveTextContent('Raise the store’s bound on the machine.');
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
    expect(await screen.findByText('Nothing needs you.')).toBeInTheDocument();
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
      } else if (path !== '/chats') {
        expect(await screen.findAllByRole('link', { name: 'Review request' })).toHaveLength(2);
      }
      expect(screen.queryByRole('button', { name: /approve/i })).toBeNull();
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
    await userEvent.click((await screen.findAllByRole('link', { name: 'Review request' }))[1]);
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

  it('a notification’s route opens its item, focused; one already answered says so', async () => {
    list = viewOf([approvalItem(), storageItem()]);
    await open(`/needs-you?item=${encodeURIComponent('approval_waiting:1:g1.1')}`, []);
    const row = await screen.findByRole('listitem', { current: true });
    expect(row).toHaveAttribute('id', 'approval_waiting:1:g1.1');
    await vi.waitFor(() => expect(row).toHaveFocus());
    expect(within(row).getByRole('link', { name: 'Review request' })).toHaveAttribute(
      'href',
      '/chats/1?approval=g1.1',
    );
    cleanup();
    FakeSource.opened = [];
    useNeedsYou.setState({ view: null, failure: null });
    list = viewOf([storageItem()]);
    await open(`/needs-you?item=${encodeURIComponent('approval_waiting:1:g1.1')}`, []);
    expect(
      await screen.findByText('That item no longer needs you: it was answered or resolved.'),
    ).toBeVisible();
  });

  it('opening an item over an out-of-date list reads again before saying it has gone', async () => {
    // The list held from before the notification, without the new item.
    useNeedsYou.setState({ view: viewOf([storageItem()], 'c1.1.0') });
    list = viewOf([approvalItem(), storageItem()]);
    const before = reads.length;
    await open(`/needs-you?item=${encodeURIComponent('approval_waiting:1:g1.1')}`, []);
    expect(screen.queryByText(/no longer needs you/)).toBeNull();
    const row = await screen.findByRole('listitem', { current: true });
    expect(row).toHaveAttribute('id', 'approval_waiting:1:g1.1');
    expect(reads.length).toBeGreaterThan(before);
    expect(screen.queryByText(/no longer needs you/)).toBeNull();
  });

  it('opening a second item never shows the first item’s check as its own', async () => {
    list = viewOf([approvalItem(), storageItem()]);
    await open(`/needs-you?item=${encodeURIComponent('approval_waiting:1:g1.1')}`, []);
    await screen.findByRole('listitem', { current: true });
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
    expect(
      await screen.findByText('That item no longer needs you: it was answered or resolved.'),
    ).toBeVisible();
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

  it('the chat list shows the same count on its tab', async () => {
    list = viewOf([approvalItem(), storageItem()]);
    await open('/chats', waitingSession(script()));
    const tab = await screen.findByRole('link', { name: /^Inbox/ });
    await vi.waitFor(() => expect(within(tab).getByLabelText('2 waiting')).toHaveTextContent('2'));
  });
});
