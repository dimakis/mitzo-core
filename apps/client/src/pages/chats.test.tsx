// The chat list end to end through the client: the real app and stores, with
// only the gateway's answers, its event streams and the window's width played
// by the test.

import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { EMPTY_CHATS } from '../data/chat/model';
import { useChat } from '../data/chat/store';
import {
  assistant,
  CHAT_RESET,
  FakeOutbox,
  FakeSource,
  opening,
  prompt,
  script,
  TURN_1,
  wireView,
  type Wire,
} from '../data/chat/test-fixtures';
import { useNeedsYou } from '../data/needs-you/store';
import { viewOf } from '../data/needs-you/test-fixtures';
import { useSession } from '../data/store';

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });

const NOW = Date.now();
const MIN = 60_000;
const running = { turn: { turn: TURN_1, state: 'running' } };

/** A chat as the gateway reads it, last active `ago` minutes ago. */
const chat = (session: string, name: string, ago: number, over: Record<string, unknown> = {}) =>
  wireView(session, {
    name,
    name_source: 'first_input',
    last_activity_at: NOW - ago * MIN,
    ...over,
  });

let views: ReturnType<typeof wireView>[];
/** Holds back the answer to the list's read until it is called. */
let answerList: (() => void) | undefined;
let resizeTo: (px: number) => void;

beforeAll(async () => {
  // Load the lazily loaded parts once, so no test waits on their first transform.
  await Promise.all([
    import('./Chat'),
    import('./Chats'),
    import('./Work'),
    import('../components/chats/ChatPane'),
    import('../components/desktop/DesktopSide'),
  ]);
  // jsdom has no modal dialogs.
  HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) {
    this.open = true;
  };
  HTMLDialogElement.prototype.close ??= function (this: HTMLDialogElement) {
    this.open = false;
  };
});

beforeEach(() => {
  answerList = undefined;
  views = [
    chat('1', 'List the files', 30),
    chat('2', 'Plan the week', 5, { awaiting_approval: true, ...running }),
    chat('3', 'Older plan', 90),
    chat('4', 'Count the lines', 10, running),
    chat('5', 'A closed plan', 1, { state: 'closed' }),
  ];
  const heard = new Set<() => void>();
  resizeTo = (px) => {
    vi.stubGlobal('innerWidth', px);
    act(() => heard.forEach((h) => h()));
  };
  vi.stubGlobal('innerWidth', 390);
  vi.stubGlobal('matchMedia', (query: string) => ({
    get matches() {
      const min = /min-width: (\d+)px/.exec(query);
      return min !== null && window.innerWidth >= Number(min[1]);
    },
    addEventListener: (_: string, h: () => void) => heard.add(h),
    removeEventListener: (_: string, h: () => void) => heard.delete(h),
  }));
  vi.stubGlobal('EventSource', FakeSource);
  const outbox = new FakeOutbox();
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
        if (answerList) await new Promise<void>((done) => (answerList = done));
        return json(200, { result: { cursor: 'c1.50.0', sessions: views } });
      }
      if (url.endsWith('/turns')) return json(200, { cursor: 'c1.50.0', turns: [] });
      const one = views.find((v) => url === `/api/sessions/${v.session}`);
      if (one) return json(200, { result: { cursor: 'c1.50.0', session: one } });
      if (url.startsWith('/api/needs-you')) return json(200, { needs_you: viewOf([]) });
      const routed = outbox.route(url, init);
      return routed ? json(routed.status, routed.body) : json(404, {});
    }),
  );
});

afterEach(() => {
  // Unmount first: a mounted app would check the login again when the store resets.
  cleanup();
  vi.useRealTimers();
  localStorage.clear();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  FakeSource.opened = [];
  useChat.setState({ ...EMPTY_CHATS, ...CHAT_RESET });
  useSession.setState({ auth: { state: 'checking' }, kernel: null });
  useNeedsYou.setState({ view: null, failure: null });
  window.history.pushState({}, '', '/');
});

async function open(path = '/chats') {
  window.history.pushState({}, '', path);
  render(<App />);
  await screen.findByRole('heading', { level: 1 });
}
const row = (name: string) => screen.findByRole('link', { name: `Open ${name}` });
const names = () =>
  screen
    .queryAllByRole('link', { name: /^Open / })
    .map((l) => l.getAttribute('aria-label')!.slice('Open '.length));
const filters = () => screen.getByRole('group', { name: 'Conversation filters' });
const press = (name: string) =>
  userEvent.click(within(filters()).getByRole('button', { name: new RegExp(`^${name}`) }));

/** The owner writes in a chat from another device. */
async function writeIn(session: string, seq = 50) {
  await act(async () => {
    FakeSource.list().send({
      ...script(session, seq, 5).ev('turn.started', prompt('9'.repeat(32), 'More')),
      at: Date.now(),
    } as Wire);
    await new Promise((r) => setTimeout(r, 20));
  });
}

describe('the chat list', () => {
  it('has every open chat in one list, the latest active first', async () => {
    await open();
    const waiting = await row('Plan the week');
    expect(names()).toEqual(['Plan the week', 'Count the lines', 'List the files', 'Older plan']);
    expect(waiting).toHaveTextContent('Waiting for you');
    expect(waiting).toHaveTextContent('Updated 5m ago');
    expect(waiting).toHaveAttribute('href', '/chats/2');
    expect(screen.getByRole('link', { name: 'New chat' })).toHaveAttribute('href', '/new');
  });

  it('filters by what is active and what needs the owner, with counts', async () => {
    await open();
    await row('Plan the week');
    expect(within(filters()).getAllByRole('button').map((b) => b.textContent!.trim())).toEqual([
      'All',
      'Active 2',
      'Needs you 1',
      'Show closed 1',
    ]);
    await press('Active');
    expect(screen.getByText('In progress')).toBeInTheDocument();
    expect(names()).toEqual(['Plan the week', 'Count the lines']);
    await press('Needs you');
    expect(screen.getByText('Waiting for you', { selector: 'p' })).toBeInTheDocument();
    expect(names()).toEqual(['Plan the week']);
    // The closed ones are shown among the rest, at their place.
    await press('Show closed');
    expect(names()[0]).toBe('A closed plan');
    expect(names()).toHaveLength(5);
    await press('Show closed');
    expect(names()).toHaveLength(4);
  });

  it('keeps a closed chat out of the filters, whatever it left open', async () => {
    views = [
      chat('5', 'A closed plan', 1, { state: 'closed', outcome_unknown: true }),
      chat('6', 'An abandoned plan', 2, { state: 'abandoned', awaiting_approval: true, ...running }),
      chat('1', 'List the files', 30, { outcome_unknown: true }),
    ];
    await open();
    await row('List the files');
    expect(within(filters()).getAllByRole('button').map((b) => b.textContent!.trim())).toEqual([
      'All',
      'Active 0',
      'Needs you 1',
      'Show closed 2',
    ]);
    await press('Needs you');
    expect(names()).toEqual(['List the files']);
  });

  it('says that a list is empty only once it is known to be', async () => {
    views = [];
    answerList = () => {};
    await open();
    expect(await screen.findByText('Loading…')).toBeInTheDocument();
    await press('Needs you');
    expect(screen.getByText('Loading…')).toBeInTheDocument();
    await act(async () => answerList!());
    expect(await screen.findByText('Nothing needs you right now')).toBeInTheDocument();
    await press('Active');
    expect(screen.getByText('No active conversations')).toBeInTheDocument();
    await press('All');
    expect(screen.getByText('Start your first conversation')).toBeInTheDocument();
  });

  it('does not say "your first conversation" when all are closed', async () => {
    views = [chat('5', 'A closed plan', 1, { state: 'closed' })];
    await open();
    expect(await screen.findByText('No open conversations')).toBeInTheDocument();
  });

  it('finds chats by title, closed ones too', async () => {
    await open();
    await row('Plan the week');
    const field = screen.getByRole('searchbox', { name: 'Search conversations' });
    await userEvent.type(field, ' PLAN ');
    expect(names()).toEqual(['A closed plan', 'Plan the week', 'Older plan']);
    expect(screen.getByText('3 results')).toBeInTheDocument();
    await userEvent.type(field, '{Backspace}ts');
    expect(screen.getByText('No matching conversations')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Clear search' }));
    expect(field).toHaveValue('');
    expect(names()).toHaveLength(4);
  });

  it('is searched from the masthead of every page but Today', async () => {
    await open('/work');
    await userEvent.click(await screen.findByRole('link', { name: 'Search chats' }));
    const field = await screen.findByRole('searchbox', { name: 'Search conversations' });
    await vi.waitFor(() => expect(field).toHaveFocus());
    field.blur();
    await userEvent.click(screen.getByRole('link', { name: 'Search chats' }));
    expect(field).toHaveFocus();

    const nav = screen.getByRole('navigation', { name: 'Main navigation' });
    await userEvent.click(within(nav).getByRole('link', { name: 'Today' }));
    await screen.findByRole('heading', { name: 'Today' });
    expect(screen.queryByRole('link', { name: 'Search chats' })).toBeNull();
  });

  it('moves a chat up a moment after it does something', async () => {
    await open();
    await row('Older plan');
    await writeIn('3');
    // Its line is right at once; its place follows.
    expect(await row('Older plan')).toHaveTextContent('Updated just now');
    expect(names().at(-1)).toBe('Older plan');
    await vi.waitFor(() => expect(names()[0]).toBe('Older plan'), { timeout: 3000 });
  });

  it('holds still while the owner is in it, and shows the latest when asked', async () => {
    await open();
    await row('Older plan');
    const field = screen.getByRole('searchbox', { name: 'Search conversations' });
    act(() => field.focus());
    await writeIn('3');
    const latest = await screen.findByRole('button', { name: /^1 updated · show latest/ });
    // Longer than a move takes.
    await act(() => new Promise((r) => setTimeout(r, 800)));
    expect(names().at(-1)).toBe('Older plan');
    await userEvent.click(latest);
    expect(names()[0]).toBe('Older plan');
    expect(screen.queryByRole('button', { name: /show latest/ })).toBeNull();
  });

  it('counts as updated only the chats it shows', async () => {
    await open();
    await row('Older plan');
    await press('Needs you');
    act(() => screen.getByRole('searchbox', { name: 'Search conversations' }).focus());
    // Not one that needs the owner, so nothing here would move.
    await writeIn('3');
    expect(screen.queryByRole('button', { name: /show latest/ })).toBeNull();
    await writeIn('2', 60);
    expect(await screen.findByRole('button', { name: /^1 updated · show latest/ })).toBeVisible();
  });

  it('keeps the page and its search when the window is made wide', async () => {
    await open();
    await row('Plan the week');
    await userEvent.type(screen.getByRole('searchbox', { name: 'Search conversations' }), 'plan');
    resizeTo(1280);
    await screen.findByRole('complementary', { name: 'Conversation preview' });
    expect(screen.getByRole('searchbox', { name: 'Search conversations' })).toHaveValue('plan');
  });
});

/** Sends one turn of a chat on its own stream, once it is open. */
async function tell(session: string) {
  const s = script(session);
  await vi.waitFor(() => {
    const own = FakeSource.opened.find((o) => o.url.endsWith(`&session=${session}`));
    if (!own) throw new Error('no stream of its own yet');
    act(() =>
      own.send(
        s.ev('session.opening', opening()),
        s.ev('session.open', { instance: 1 }),
        s.ev('turn.started', prompt(TURN_1, 'What is **here**?')),
        s.ev('turn.content', assistant(TURN_1, 'I will look.')),
        s.ev('turn.content', assistant(TURN_1, 'Two [files](https://example.com).')),
      ),
    );
  });
}

describe('on a phone', () => {
  it('a row’s actions show the chat without opening it: its last messages and what is known of it', async () => {
    await open();
    await row('List the files');
    await userEvent.click(screen.getByRole('button', { name: 'Actions for List the files' }));
    const peek = await screen.findByRole('dialog', { name: 'Preview List the files' });
    expect(window.location.pathname).toBe('/chats');
    await tell('1');
    // What the assistant said in one turn is one message, and a link in it is only text.
    expect(await within(peek).findByText('here')).toBeInTheDocument();
    expect(within(peek).getAllByRole('article').map((a) => a.textContent)).toEqual([
      expect.stringContaining('You'),
      expect.stringMatching(/^AssistantI will look\.\s*Two files\.$/),
    ]);
    expect(within(peek).queryByRole('link')).toBeNull();
    await userEvent.click(within(peek).getByText('Session details'));
    expect(peek).toHaveTextContent('ModeAgent');
    expect(peek).toHaveTextContent('Budget3 of 100 requests used');

    // Its own session of user-event brings a clipboard, which jsdom has not.
    const user = userEvent.setup();
    await user.click(within(peek).getByRole('button', { name: 'Copy session ID' }));
    expect(await within(peek).findByText('Session ID copied')).toBeInTheDocument();
    expect(await navigator.clipboard.readText()).toBe('1');

    await userEvent.click(within(peek).getByRole('button', { name: 'Close preview' }));
    expect(screen.queryByRole('dialog')).toBeNull();
    // Nothing follows the chat once it is closed.
    expect(FakeSource.opened.filter((o) => o.url.includes('&session=1')).at(-1)!.readyState).toBe(2);
  });

  it('the preview of a chat with no message to show says so, once it has had time to load', async () => {
    await open();
    await row('List the files');
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
    fireEvent.click(screen.getByRole('button', { name: 'Actions for List the files' }));
    const peek = screen.getByRole('dialog', { name: 'Preview List the files' });
    await pass(200);
    const own = FakeSource.opened.find((o) => o.url.endsWith('&session=1'))!;
    const s = script('1');
    // A reader that may not read content is sent the turn without it.
    const unread = { ...prompt(TURN_1, ''), content: undefined };
    own.send(
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', unread),
    );
    await pass(1000);
    expect(within(peek).getByText('Loading preview…')).toBeInTheDocument();
    await pass(1500);
    expect(within(peek).getByText('No messages to show.')).toBeInTheDocument();
    expect(within(peek).queryByText('Loading preview…')).toBeNull();
  });

  it('a long press opens the actions and not the chat; a tap opens the chat', async () => {
    await open();
    const link = await row('List the files');
    fireEvent.touchStart(link, { touches: [{ clientX: 10, clientY: 10 }] });
    const peek = await screen.findByRole('dialog', { name: 'Preview List the files' });
    fireEvent.touchEnd(link);
    fireEvent.click(link, { detail: 1 });
    expect(window.location.pathname).toBe('/chats');
    fireEvent(peek, new Event('cancel', { cancelable: true }));
    await vi.waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());

    // A finger that moves scrolls: it presses nothing.
    fireEvent.touchStart(link, { touches: [{ clientX: 10, clientY: 10 }] });
    fireEvent.touchMove(link, { touches: [{ clientX: 10, clientY: 40 }] });
    await act(() => new Promise((r) => setTimeout(r, 600)));
    expect(screen.queryByRole('dialog')).toBeNull();

    await userEvent.click(link);
    expect(window.location.pathname).toBe('/chats/1');
  });

  it('opens the chat from its preview', async () => {
    await open();
    await row('List the files');
    await userEvent.click(screen.getByRole('button', { name: 'Actions for List the files' }));
    const peek = await screen.findByRole('dialog');
    await userEvent.click(within(peek).getByRole('button', { name: 'Open conversation' }));
    expect(window.location.pathname).toBe('/chats/1');
  });
});

describe('in a wide window', () => {
  const pane = () => screen.findByRole('complementary', { name: 'Conversation preview' });
  beforeEach(() => vi.stubGlobal('innerWidth', 1280));

  it('shows the first chat beside the list, and another at a click', async () => {
    await open();
    expect(await within(await pane()).findByRole('heading', { name: 'Plan the week' })).toBeInTheDocument();
    await userEvent.click(await row('List the files'));
    expect(window.location.pathname).toBe('/chats');
    expect(await row('List the files')).toHaveAttribute('aria-current', 'true');
    const shown = await pane();
    expect(within(shown).getByRole('heading', { name: 'List the files' })).toBeInTheDocument();
    await tell('1');
    expect(await within(shown).findByText('here')).toBeInTheDocument();
    expect(within(shown).getByRole('link', { name: 'Open conversation' })).toHaveAttribute(
      'href',
      '/chats/1',
    );
  });

  it('opens a chat at a double click, and at Enter', async () => {
    await open();
    await userEvent.dblClick(await row('List the files'));
    expect(window.location.pathname).toBe('/chats/1');
    act(() => window.history.back());
    const link = await screen.findByRole('link', { name: 'Open Older plan' });
    act(() => link.focus());
    expect(within(await pane()).getByRole('heading', { name: 'Older plan' })).toBeInTheDocument();
    await userEvent.keyboard('{Enter}');
    expect(window.location.pathname).toBe('/chats/3');
  });

  it('has a menu at the pointer, with the details, and gives the focus back', async () => {
    await open();
    const link = await row('List the files');
    fireEvent.contextMenu(link, { clientX: 300, clientY: 200 });
    const menu = await screen.findByRole('menu', { name: 'Session actions' });
    expect(within(menu).getAllByRole('menuitem').map((b) => b.textContent)).toEqual([
      'Open conversation',
      'Copy session ID',
      'Session details',
    ]);
    expect(within(menu).getByRole('menuitem', { name: 'Open conversation' })).toHaveFocus();
    await userEvent.keyboard('{ArrowUp}');
    expect(within(menu).getByRole('menuitem', { name: 'Session details' })).toHaveFocus();
    await userEvent.keyboard('{Escape}');
    expect(screen.queryByRole('menu')).toBeNull();
    expect(link).toHaveFocus();

    fireEvent.contextMenu(link, { clientX: 300, clientY: 200 });
    await userEvent.click(await screen.findByRole('menuitem', { name: 'Session details' }));
    const details = screen.getByRole('dialog', { name: 'Session details' });
    expect(details).toHaveTextContent('Session ID1');
    await userEvent.click(within(details).getByRole('button', { name: 'Close' }));
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('closes the menu at a press outside it', async () => {
    await open();
    await userEvent.click(await screen.findByRole('button', { name: 'Actions for Older plan' }));
    await screen.findByRole('menu');
    await userEvent.click(screen.getByRole('heading', { name: 'Chats' }));
    expect(screen.queryByRole('menu')).toBeNull();
  });

  it('beside an open chat, the list has the same order, and those that need the owner first', async () => {
    await open('/chats/1');
    const side = await screen.findByRole('region', { name: 'Conversations' });
    const group = (name: string) =>
      within(within(side).getByRole('region', { name }))
        .getAllByRole('link')
        .map((l) => l.querySelector('.session-panel-item-summary')!.textContent);
    await within(side).findByText('Older plan');
    expect(group('Needs you')).toEqual(['Plan the week']);
    expect(group('Recent conversations')).toEqual(['Count the lines', 'List the files', 'Older plan']);
    await writeIn('3');
    // A moment later, as on the page.
    expect(group('Recent conversations').at(-1)).toBe('Older plan');
    await vi.waitFor(() => expect(group('Recent conversations')[0]).toBe('Older plan'), {
      timeout: 3000,
    });
  });

  it('keeps the width the pane is given', async () => {
    await open();
    const divider = await screen.findByRole('separator', { name: 'Resize conversation preview' });
    expect(divider).toHaveAttribute('aria-valuetext', '36%');
    act(() => divider.focus());
    // It is after the list, so the left arrow makes it wider.
    await userEvent.keyboard('{ArrowLeft}');
    expect(divider).toHaveAttribute('aria-valuetext', '38%');
    expect((await pane()).style.flexBasis).toBe('38%');
    expect(localStorage.getItem('mitzo-session-preview-width')).toBe('38');
    await userEvent.keyboard('{Home}{ArrowRight}');
    expect(divider).toHaveAttribute('aria-valuetext', '26%');
    await userEvent.dblClick(divider);
    expect(divider).toHaveAttribute('aria-valuetext', '36%');
  });
});
