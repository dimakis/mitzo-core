// Slice 8, the approval card's acceptance (docs/app.md sections 4.3 and 9),
// end to end through the client: the real app, stores and gateway client,
// with only the gateway's HTTP answers and its event stream played by the
// test, as the gateway would send them.

import { act, cleanup, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { expiry } from '../components/chat/ApprovalCard';
import { EMPTY_CHATS } from '../data/chat/model';
import { EMPTY_OUTBOX } from '../data/chat/outbox';
import { askAgainPrompt, useChat } from '../data/chat/store';
import {
  FakeOutbox,
  FakeSource,
  opening,
  prompt,
  proposed,
  script,
  TURN_1,
  waitingSession,
  wireView,
  type Wire,
} from '../data/chat/test-fixtures';
import type { NeedsYouItem, NeedsYouView } from '../data/gateway';
import { useNeedsYou } from '../data/needs-you/store';
import { viewOf } from '../data/needs-you/test-fixtures';
import { useOpen } from '../data/open/store';
import { CLAUDE, TOOLS } from '../data/open/test-fixtures';
import { useSession } from '../data/store';

interface Envelope {
  id: string;
  command: Record<string, unknown>;
}

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });

const admitted = () =>
  json(200, { result: { answer: 'admitted', receipt: { command: 'c', step: 1 } } });

let commands: Envelope[];
let answer: (e: Envelope) => Response;
let list: NeedsYouView;
/** What the kernel's manifests say of their tools. */
let manifests: unknown[];
let dismissed: string[];
/** The gateway's outbox routes, as the fake gateway answers them. */
let outbox: FakeOutbox;
/** What the gateway's `/api/sessions` answers, as of `listCursor`. */
let views: ReturnType<typeof wireView>[];
let listCursor: string;

beforeEach(() => {
  commands = [];
  dismissed = [];
  answer = admitted;
  manifests = [{ ...CLAUDE, tools: TOOLS }];
  list = viewOf([]);
  outbox = new FakeOutbox();
  views = [wireView('1', { name: 'List the files', name_source: 'first_input' })];
  listCursor = 'start';
  vi.stubGlobal('EventSource', FakeSource);
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      const a = outbox.route(url, init);
      if (a) return json(a.status, a.body);
      if (url === '/api/me') {
        return json(200, {
          device: 'iPhone',
          expires_at: 1_900_000_000_000,
          kernel: { state: 'connected', owner: 'o1', generation: 3 },
        });
      }
      if (url === '/api/needs-you/dismiss') {
        dismissed.push(JSON.parse(String(init?.body)).id);
        list = { ...list, items: list.items.filter((i) => !dismissed.includes(i.id)) };
        return json(200, {});
      }
      if (url.startsWith('/api/needs-you')) return json(200, { needs_you: list });
      if (url === '/api/command') {
        const e = JSON.parse(String(init?.body)) as Envelope;
        commands.push(e);
        return answer(e);
      }
      if (url === '/api/manifests') {
        return json(200, { result: { cursor: listCursor, manifests } });
      }
      if (url === '/api/sessions') {
        return json(200, { result: { cursor: listCursor, sessions: views } });
      }
      const one = /^\/api\/sessions\/(.+)$/.exec(url);
      if (one) {
        const session = views.find((v) => v.session === one[1]);
        return session
          ? json(200, { result: { cursor: listCursor, session } })
          : json(404, { refused: { code: 'unknown_session' } });
      }
      return json(404, {});
    }),
  );
});

beforeAll(async () => {
  await Promise.all([import('./Chat'), import('./Chats'), import('./NeedsYou')]);
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  FakeSource.opened = [];
  useChat.setState({
    ...EMPTY_CHATS,
    listed: false,
    stream: { state: 'idle' },
    transcripts: {},
    actions: {},
    outbox: EMPTY_OUTBOX,
    outboxRead: { state: 'idle' },
    drafts: {},
    askedAgain: {},
  });
  useSession.setState({ auth: { state: 'checking' }, kernel: null });
  useNeedsYou.setState({ view: null, failure: null, dismissing: {} });
  useOpen.setState({ manifests: { state: 'idle' } });
  window.history.pushState({}, '', '/');
});

/**
 * Opens the app at `path`: it reads the sessions, then follows the events
 * after the read. At a chat it also follows that chat's own events from the
 * start; `events` are sent on that stream.
 */
async function open(path: string, events: Wire[] = []) {
  window.history.pushState({}, '', path);
  render(<App />);
  await vi.waitFor(() =>
    expect(FakeSource.opened.map((s) => s.url)).toContain(`/api/events?after=${listCursor}`),
  );
  const chat = /^\/chats\/(.+)$/.exec(path);
  if (chat) {
    await vi.waitFor(() =>
      expect(FakeSource.opened.map((s) => s.url)).toContain(
        `/api/events?after=start&session=${chat[1]}`,
      ),
    );
  }
  await stream(...events);
}

/**
 * Sends events as the gateway would: on the open chat's own stream when there
 * is one, else on the list's. Then lets the store fold them.
 */
async function stream(...events: Wire[]) {
  const open = [...FakeSource.opened].reverse().filter((s) => s.readyState !== 2);
  const target = open.find((s) => s.url.includes('&session=')) ?? open[0];
  if (!target) throw new Error('no open stream');
  await act(async () => {
    target.send(...events);
    await new Promise((r) => setTimeout(r, 30));
  });
}

const card = () => screen.queryByRole('region', { name: 'Approval required' });

const expiredItem = (): NeedsYouItem => ({
  id: 'approval_expired:1:g1.1',
  kind: 'approval_expired',
  group: 'decision',
  reason: 'expired',
  since: 1_796_950_007_000,
  cursor: 'c1.7.0',
  session: '1',
  session_revision: 7,
  mode: 'agent',
  detail: { op: 'g1.1', turn: TURN_1, tool: 'Bash', class: 'effectful' },
  resolve: [
    { by: 'application', action: 'ask_again' },
    { by: 'application', action: 'not_needed' },
  ],
});

describe('the approval card', () => {
  it('answered after thirty minutes still works: the client keeps no timer', async () => {
    const start = Date.now();
    await open('/chats/1', waitingSession(script()));
    await screen.findByRole('region', { name: 'Approval required' });
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(start + 30 * 60_000);
    const approve = within(card() as HTMLElement).getByRole('button', { name: 'Approve' });
    expect(approve).toBeEnabled();
    vi.useRealTimers();
    await userEvent.click(approve);
    await vi.waitFor(() => expect(commands).toHaveLength(1));
    expect(commands[0].command).toEqual({
      method: 'op.approve',
      session: '1',
      op: 'g1.1',
      approval: '1',
    });
  });

  it('answered on another device, it leaves this one on the next event', async () => {
    const s = script();
    await open('/chats/1', waitingSession(s));
    expect(card()).not.toBeNull();
    await stream(
      s.ev('op.dispatching', {
        op: 'g1.1',
        policy_revision: 1,
        target: { instance: 1 },
        approval: '1',
      }),
    );
    expect(card()).toBeNull();
    expect(commands).toHaveLength(0);
  });

  it('a late answer shows the kernel’s refusal once the card has left', async () => {
    const s = script();
    await open('/chats/1', waitingSession(s));
    answer = () => json(409, { refused: { code: 'stale' } });
    await userEvent.click(within(card() as HTMLElement).getByRole('button', { name: 'Approve' }));
    await vi.waitFor(() => expect(commands).toHaveLength(1));
    await stream(s.ev('op.denied', { op: 'g1.1', reason: 'expired' }));
    expect(card()).toBeNull();
    expect(await screen.findByText(/Too late: the kernel refused the answer as stale/)).toBeVisible();
  });

  it('Ask again after a lost answer keeps its message, and one retry stores it', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const s = script();
    await open('/chats/1', waitingSession(s));
    await stream(s.ev('op.denied', { op: 'g1.1', reason: 'expired' }));
    // The post's answer is lost: whether the gateway stored it is unknown.
    outbox.intercept = (kind) =>
      kind === 'post' ? { status: 503, body: { gateway: { code: 'outcome_unknown' } } } : undefined;
    await userEvent.click(screen.getByRole('button', { name: 'Ask again' }));
    await vi.waitFor(() => expect(outbox.of('post')).toHaveLength(1));
    expect(commands).toHaveLength(0);
    // The ask is underway, so the offer goes; its row says what became of it.
    expect(await screen.findByText(/Asked the agent again\./)).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Ask again' })).toBeNull();
    outbox.intercept = () => undefined;
    // The same message, under the same ID, is posted again shortly: it
    // cannot be stored twice.
    await vi.waitFor(
      () => {
        expect(outbox.of('post')).toHaveLength(2);
        expect(outbox.of('post')[1].body).toEqual(outbox.of('post')[0].body);
      },
      { timeout: 4000 },
    );
  });

  it('an Ask again already in the log is not offered again, after a reload or on another device', async () => {
    const s = script();
    await open('/chats/1', [
      ...waitingSession(s),
      s.ev('op.denied', { op: 'g1.1', reason: 'expired' }),
      s.ev('turn.ended', { turn: TURN_1, reason: 'completed' }),
      s.ev('turn.started', prompt('3'.repeat(32), askAgainPrompt('Bash', 'g1.1'))),
    ]);
    expect(await screen.findByText(/Asked the agent again\./)).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Ask again' })).toBeNull();
  });

  it('asking again about one expired call of a tool does not mark another call of it', async () => {
    const s = script();
    await open('/chats/1', [
      ...waitingSession(s),
      s.ev('op.proposed', proposed('g1.2', TURN_1, 'Bash', { command: 'pwd' })),
      s.ev('op.awaiting_approval', { op: 'g1.2', approval: '2', expires_at: 1_797_000_000_000, shown: [] }),
      s.ev('op.denied', { op: 'g1.1', reason: 'expired' }),
      s.ev('op.denied', { op: 'g1.2', reason: 'expired' }),
      s.ev('turn.ended', { turn: TURN_1, reason: 'completed' }),
      s.ev('turn.started', prompt('3'.repeat(32), askAgainPrompt('Bash', 'g1.1'))),
    ]);
    expect(await screen.findAllByText(/Expired, not answered\./)).toHaveLength(2);
    expect(screen.getAllByText(/Asked the agent again\./)).toHaveLength(1);
    expect(screen.getAllByRole('button', { name: 'Ask again' })).toHaveLength(1);
  });

  it('the expiry shows its day when it is not today', () => {
    const now = new Date(2026, 11, 17, 14, 5);
    const today = new Date(2026, 11, 17, 18, 0);
    const tomorrow = new Date(2026, 11, 18, 14, 5);
    const time = (d: Date) => d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
    const day = (d: Date) =>
      d.toLocaleDateString(undefined, { weekday: 'short', day: 'numeric', month: 'short' });
    expect(expiry(today.getTime(), now)).toBe(`Expires ${time(today)}`);
    expect(expiry(tomorrow.getTime(), now)).toBe(`Expires ${day(tomorrow)}, ${time(tomorrow)}`);
  });

  it('an expired approval stays in the chat with "Ask again", the owner\'s writing through the outbox', async () => {
    const s = script();
    await open('/chats/1', waitingSession(s));
    await stream(s.ev('op.denied', { op: 'g1.1', reason: 'expired' }));
    expect(card()).toBeNull();
    expect(screen.getByText(/Expired, not answered\./)).toBeVisible();
    await userEvent.click(screen.getByRole('button', { name: 'Ask again' }));
    // The ask is a message to the gateway's outbox, not a command to the
    // kernel: a stop's hold is not jumped over, and the ask waits its turn
    // like any other writing (Centaur CEN-15A381A70364).
    await vi.waitFor(() => expect(outbox.of('post')).toHaveLength(1));
    expect(commands).toHaveLength(0);
    expect(outbox.of('post')[0].body).toEqual({
      id: 'ask.1.g1.1',
      session: '1',
      text: askAgainPrompt('Bash', 'g1.1'),
    });
    // Offered once.
    expect(await screen.findByText(/Asked the agent again\./)).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Ask again' })).toBeNull();
  });

  it('an expired approval stays listed in Needs you, with Ask again and Not needed', async () => {
    const s = script();
    list = viewOf([expiredItem()]);
    await open('/needs-you');
    // The item's chat is followed, as the chat page follows it.
    await vi.waitFor(() =>
      expect(FakeSource.opened.map((o) => o.url)).toContain('/api/events?after=start&session=1'),
    );
    await stream(...waitingSession(s), s.ev('op.denied', { op: 'g1.1', reason: 'expired' }));
    const row = await screen.findByRole('listitem');
    expect(row).toHaveTextContent('Expired, not answered');
    expect(within(row).queryByRole('button', { name: 'Approve' })).toBeNull();
    await userEvent.click(within(row).getByRole('button', { name: 'Ask again' }));
    await vi.waitFor(() => expect(outbox.of('post')).toHaveLength(1));
    expect(outbox.of('post')[0].body).toMatchObject({ id: 'ask.1.g1.1', session: '1' });
    await userEvent.click(within(row).getByRole('button', { name: 'Not needed' }));
    await vi.waitFor(() => expect(dismissed).toEqual(['approval_expired:1:g1.1']));
    expect(await screen.findByText('Nothing needs you.')).toBeVisible();
  });

  it('an Ask again already in the log is not offered in Needs you either, after a reload or on another device', async () => {
    const s = script();
    list = viewOf([expiredItem()]);
    await open('/needs-you');
    await vi.waitFor(() =>
      expect(FakeSource.opened.map((o) => o.url)).toContain('/api/events?after=start&session=1'),
    );
    await stream(
      ...waitingSession(s),
      s.ev('op.denied', { op: 'g1.1', reason: 'expired' }),
      s.ev('turn.ended', { turn: TURN_1, reason: 'completed' }),
      s.ev('turn.started', prompt('3'.repeat(32), askAgainPrompt('Bash', 'g1.1'))),
    );
    const row = await screen.findByRole('listitem');
    expect(row).toHaveTextContent('Asked the agent again');
    expect(within(row).queryByRole('button', { name: 'Ask again' })).toBeNull();
    expect(within(row).getByRole('button', { name: 'Not needed' })).toBeEnabled();
  });

  it('Ask again waits for the chat events before it can be tapped', async () => {
    const s = script();
    list = viewOf([expiredItem()]);
    await open('/needs-you');
    const row = await screen.findByRole('listitem');
    // The chat's stream is open, but its log has not arrived: whether the
    // operation was asked about before is not known yet, so an early tap
    // after a reload or on another device cannot submit a second turn.
    const ask = within(row).getByRole('button', { name: 'Ask again' });
    await vi.waitFor(() =>
      expect(FakeSource.opened.map((o) => o.url)).toContain('/api/events?after=start&session=1'),
    );
    expect(ask).toBeDisabled();
    await stream(...waitingSession(s), s.ev('op.denied', { op: 'g1.1', reason: 'expired' }));
    await vi.waitFor(() => expect(ask).toBeEnabled());
    await userEvent.click(ask);
    await vi.waitFor(() => expect(outbox.of('post')).toHaveLength(1));
    expect(outbox.of('post')[0].body).toMatchObject({ id: 'ask.1.g1.1', session: '1' });
  });

  it('two Needs-you items of one chat keep its events followed while either remains', async () => {
    const s = script();
    const second = (): NeedsYouItem => ({
      ...expiredItem(),
      id: 'approval_expired:1:g1.2',
      detail: { ...expiredItem().detail, op: 'g1.2' },
    });
    list = viewOf([expiredItem(), second()]);
    await open('/needs-you');
    await vi.waitFor(() =>
      expect(FakeSource.opened.map((o) => o.url)).toContain('/api/events?after=start&session=1'),
    );
    await stream(
      ...waitingSession(s),
      s.ev('op.denied', { op: 'g1.1', reason: 'expired' }),
      s.ev('op.denied', { op: 'g1.2', reason: 'expired' }),
    );
    const rows = screen.getAllByRole('listitem');
    expect(rows).toHaveLength(2);
    // The second item leaves: the chat's events stay followed for the first
    // (its follower is not the dismissed item's to stop).
    await userEvent.click(within(rows[1]).getByRole('button', { name: 'Not needed' }));
    await vi.waitFor(() => expect(screen.getAllByRole('listitem')).toHaveLength(1));
    await stream(
      s.ev('turn.ended', { turn: TURN_1, reason: 'completed' }),
      s.ev('turn.started', prompt('3'.repeat(32), askAgainPrompt('Bash', 'g1.1'))),
    );
    const row = screen.getByRole('listitem');
    await vi.waitFor(() => expect(row).toHaveTextContent('Asked the agent again'));
    expect(within(row).queryByRole('button', { name: 'Ask again' })).toBeNull();
  });

  it('"Switch this chat to Auto" sends a mode change, and the approval resolves by the kernel’s rule', async () => {
    const s = script();
    await open('/chats/1', waitingSession(s));
    await userEvent.click(
      within(card() as HTMLElement).getByRole('button', { name: 'Switch this chat to Auto' }),
    );
    await vi.waitFor(() => expect(commands).toHaveLength(1));
    expect(commands[0].command).toEqual({
      method: 'session.set_mode',
      session: '1',
      expect_policy: 1,
      mode: 'auto',
    });
    // The kernel revalidates the waiting approval under Auto and dispatches it.
    await stream(
      s.ev('session.mode_changed', { mode: 'auto', policy_revision: 2 }),
      s.ev('op.dispatching', { op: 'g1.1', policy_revision: 2, target: { instance: 1 } }),
    );
    expect(card()).toBeNull();
  });

  it('offers Auto only for a shell command in Agent mode', async () => {
    const s = script();
    await open('/chats/1', [
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'Save a note')),
      s.ev('op.proposed', { ...proposed('g1.1', TURN_1, 'save_note', {}), kind: 'kernel' }),
      s.ev('op.awaiting_approval', { op: 'g1.1', approval: '1', expires_at: 1_797_000_000_000, shown: [] }),
    ]);
    expect(card()).not.toBeNull();
    expect(
      within(card() as HTMLElement).queryByRole('button', { name: 'Switch this chat to Auto' }),
    ).toBeNull();
  });

  it('the gateway restarting with an approval pending changes nothing', async () => {
    const s = script();
    await open('/chats/1', waitingSession(s));
    const chatStream = FakeSource.opened.find((o) => o.url.includes('&session=1'))!;
    await act(async () => {
      chatStream.closeFromServer();
      // The chat's own stream opens again after its first backoff, from the
      // last cursor it saw.
      await new Promise((r) => setTimeout(r, 1_200));
    });
    await vi.waitFor(() =>
      expect(FakeSource.opened.map((o) => o.url)).toContain('/api/events?after=c1.6.0&session=1'),
    );
    expect(card()).not.toBeNull();
    await userEvent.click(within(card() as HTMLElement).getByRole('button', { name: 'Approve' }));
    await vi.waitFor(() => expect(commands).toHaveLength(1));
    expect(commands[0].command).toMatchObject({ method: 'op.approve', approval: '1' });
  });
});

describe('allowing a tool in this chat', () => {
  /** A chat where one of Mitzo's own tools waits, in Auto. */
  const waits = (s = script(), tool = 'gws_run') => [
    s.ev('session.opening', opening('auto')),
    s.ev('session.open', { instance: 1 }),
    s.ev('turn.started', prompt(TURN_1, 'What is on today?')),
    s.ev('op.proposed', proposed('g1.1', TURN_1, tool, { args: ['calendar', '+agenda'] }, 'kernel')),
    s.ev('op.awaiting_approval', { op: 'g1.1', approval: '1', expires_at: 1_797_000_000_000, shown: [] }),
  ];
  beforeEach(() => {
    views = [wireView('1', { name: 'What is on today?', name_source: 'first_input', overrides: [] })];
  });
  const allowed = (tools: string[], policy_revision: number) => ({ tools, policy_revision });
  const allow = () => within(card() as HTMLElement).queryByRole('button', { name: 'Allow in this chat' });
  const tapAllow = async () => userEvent.click(await screen.findByRole('button', { name: 'Allow in this chat' }));
  const sent = () => commands.map((c) => c.command);
  const LIST = { method: 'session.set_overrides', session: '1', expect_policy: 1, tools: ['gws_run'] };
  const APPROVE = { method: 'op.approve', session: '1', op: 'g1.1', approval: '1' };
  const refusing = (method: string, code: string) => (e: Envelope) =>
    e.command.method === method ? json(409, { refused: { code } }) : admitted();
  const losing = (method: string) => (e: Envelope) =>
    e.command.method === method ? json(502, { gateway: { code: 'outcome_unknown' } }) : admitted();

  it('allows the tool first, then approves the request, and says what it does', async () => {
    await open('/chats/1', waits());
    await screen.findByRole('button', { name: 'Allow in this chat' });
    expect(card()).toHaveTextContent(
      'Allow in this chat also lets gws_run run here without asking, in every mode, until you take it back',
    );
    await tapAllow();
    await vi.waitFor(() => expect(sent()).toEqual([LIST, APPROVE]));
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('keeps the tools already allowed, at the revision that list was last changed', async () => {
    const s = script();
    await open('/chats/1', waits(s));
    await stream(s.ev('session.overrides_changed', allowed(['note_add'], 4)));
    await tapAllow();
    await vi.waitFor(() =>
      expect(sent()).toEqual([{ ...LIST, expect_policy: 4, tools: ['note_add', 'gws_run'] }, APPROVE]),
    );
  });

  it.each([
    ['a tool of the harness', () => waitingSession(script())],
    ['a tool the kernel always asks about', () => waits(script(), 'web_read')],
    ['a tool that opens a chat', () => waits(script(), 'chat_open')],
    ['a tool no manifest names', () => waits(script(), 'gws_send')],
  ])('is not offered for %s', async (_what, events) => {
    await open('/chats/1', events());
    await vi.waitFor(() => expect(useOpen.getState().manifests.state).toBe('loaded'));
    expect(card()).not.toBeNull();
    expect(allow()).toBeNull();
  });

  it('is not offered by a kernel that does not say what a tool’s mark is', async () => {
    manifests = [CLAUDE];
    await open('/chats/1', waits());
    await vi.waitFor(() => expect(useOpen.getState().manifests.state).toBe('loaded'));
    expect(card()).not.toBeNull();
    expect(allow()).toBeNull();
  });

  it('a request that waits although its tool is allowed says so, and offers Approve', async () => {
    const s = script();
    await open('/chats/1', waits(s));
    await stream(s.ev('session.overrides_changed', allowed(['gws_run'], 2)));
    expect(card()).toHaveTextContent('gws_run is allowed in this chat, but this call still needs your answer.');
    expect(allow()).toBeNull();
  });

  it('if the tool could not be allowed, the request is not approved and still waits', async () => {
    answer = refusing('session.set_overrides', 'stale');
    await open('/chats/1', waits());
    await tapAllow();
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'gws_run was not allowed in this chat, and this request still waits. The session changed since this screen was drawn.',
    );
    expect(sent()).toEqual([LIST]);
    expect(card()).not.toBeNull();
  });

  it('a lost answer to the first is sent again unchanged, and only then is the request approved', async () => {
    answer = losing('session.set_overrides');
    await open('/chats/1', waits());
    await tapAllow();
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent(
      'gws_run may or may not be allowed in this chat. This request is not approved yet.',
    );
    expect(sent()).toEqual([LIST]);
    answer = admitted;
    await userEvent.click(within(alert).getByRole('button', { name: 'Send again' }));
    await vi.waitFor(() => expect(sent()).toEqual([LIST, LIST, APPROVE]));
    expect(commands[1]).toEqual(commands[0]);
    await vi.waitFor(() => expect(screen.queryByRole('alert')).toBeNull());
  });

  it('a lost answer to the second says the tool is allowed, and sends only the second again', async () => {
    answer = losing('op.approve');
    await open('/chats/1', waits());
    await tapAllow();
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent(
      'gws_run is allowed in this chat now. This request may or may not be approved.',
    );
    answer = admitted;
    await userEvent.click(within(alert).getByRole('button', { name: 'Send again' }));
    await vi.waitFor(() => expect(sent()).toEqual([LIST, APPROVE, APPROVE]));
    expect(commands[2]).toEqual(commands[1]);
  });

  it('if the request ended first, it says the chat has the permission and the call was not approved', async () => {
    const s = script();
    answer = refusing('op.approve', 'stale');
    await open('/chats/1', waits(s));
    await tapAllow();
    await vi.waitFor(() => expect(sent()).toEqual([LIST, APPROVE]));
    await stream(
      s.ev('session.overrides_changed', allowed(['gws_run'], 2)),
      s.ev('op.denied', { op: 'g1.1', reason: 'expired' }),
    );
    expect(card()).toBeNull();
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'gws_run is allowed in this chat now, but this tap did not approve the request. It had already been answered or had expired.',
    );
  });

  it('one tap is one change, however often it is tapped', async () => {
    let let_go = () => {};
    const gate = new Promise<void>((r) => (let_go = r));
    const fetched = globalThis.fetch;
    vi.stubGlobal('fetch', async (url: string, init?: RequestInit) => {
      const r = await fetched(url, init);
      if (url === '/api/command') await gate;
      return r;
    });
    await open('/chats/1', waits());
    await tapAllow();
    for (const name of ['Allow in this chat', 'Approve', 'Reject']) {
      expect(within(card() as HTMLElement).getByRole('button', { name })).toBeDisabled();
    }
    await tapAllow();
    await act(async () => let_go());
    await vi.waitFor(() => expect(sent()).toEqual([LIST, APPROVE]));
  });

  it('the chat’s settings list what is allowed, and take it back when the kernel says so', async () => {
    const s = script();
    await open('/chats/1', waits(s));
    const region = () => screen.getByRole('region', { name: 'Chat settings' });
    await userEvent.click(screen.getByRole('button', { name: 'Chat settings' }));
    expect(within(region()).queryByText('Allowed in this chat')).toBeNull();
    await stream(s.ev('session.overrides_changed', allowed(['note_add', 'gws_run'], 3)));
    expect(within(region()).getAllByRole('listitem').map((l) => l.firstChild?.textContent)).toEqual([
      'note_add',
      'gws_run',
    ]);
    await userEvent.click(within(region()).getByRole('button', { name: 'Take back gws_run' }));
    await vi.waitFor(() => expect(sent()).toEqual([{ ...LIST, expect_policy: 3, tools: ['note_add'] }]));
    // Admitted is not changed: the row goes on the kernel's event.
    expect(within(region()).getAllByRole('listitem')).toHaveLength(2);
    await stream(s.ev('session.overrides_changed', allowed([], 4)));
    expect(within(region()).queryByText('Allowed in this chat')).toBeNull();
  });

  it('a take-back the kernel refuses says so in the settings, and the tool stays listed', async () => {
    const s = script();
    answer = refusing('session.set_overrides', 'stale');
    await open('/chats/1', [...waits(s), s.ev('session.overrides_changed', allowed(['gws_run'], 2))]);
    await userEvent.click(screen.getByRole('button', { name: 'Chat settings' }));
    const region = screen.getByRole('region', { name: 'Chat settings' });
    await userEvent.click(within(region).getByRole('button', { name: 'Take back gws_run' }));
    expect(await within(region).findByRole('alert')).toHaveTextContent('The session changed since');
    expect(within(region).getByRole('button', { name: 'Take back gws_run' })).toBeEnabled();
  });
});
