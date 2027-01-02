// The room screen end to end through the client (docs/rooms.md section 9,
// slice 7): the real app and stores, with the gateway's answers, its event
// streams and a recorded room log played by the test. "Decision N" is the
// owner's decision of that number in docs/rooms.md section 10.

import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { EMPTY_CHATS } from '../data/chat/model';
import { useChat } from '../data/chat/store';
import {
  CHAT_RESET,
  FakeOutbox,
  FakeSource,
  prompt,
  script,
  TURN_1,
  waitingSession,
  wireView,
  type Wire,
} from '../data/chat/test-fixtures';
import type { NeedsYouItem } from '../data/gateway';
import { useNeedsYou } from '../data/needs-you/store';
import { approvalItem, recoveryHoldItem } from '../data/needs-you/test-fixtures';
import { useRooms } from '../data/rooms/store';
import { cycle, recorder, SESSIONS, SHA_2, type WireEntry } from '../data/rooms/test-fixtures';
import { useSession } from '../data/store';

type Body = Record<string, unknown>;

/** Every request with a body, in order. */
let sent: { url: string; body: Body }[];
/** Every address read. */
let read: string[];
let views: ReturnType<typeof wireView>[];
let needsItems: NeedsYouItem[];
/** Answers a room's request, in place of accepting it. */
let refuse: (() => Response) | undefined;

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });

const running = { turn: { turn: TURN_1, origin: 'agent:12', state: 'running' } };

/** The members' sessions, each with what is particular to it. */
const members = (over: Partial<Record<keyof typeof SESSIONS, Body>> = {}) =>
  Object.entries(SESSIONS).map(([handle, session]) =>
    wireView(session, { mode: handle === 'builder' ? 'agent' : 'ask', ...over[handle as keyof typeof SESSIONS] }),
  );

beforeEach(() => {
  sent = [];
  read = [];
  views = members();
  needsItems = [];
  refuse = undefined;
  const outbox = new FakeOutbox();
  vi.stubGlobal('EventSource', FakeSource);
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      if (init?.body) sent.push({ url, body: JSON.parse(String(init.body)) as Body });
      else read.push(url);
      if (url === '/api/me') {
        return json(200, {
          device: 'iPhone',
          expires_at: 1_900_000_000_000,
          kernel: { state: 'connected', owner: 'o1', generation: 3 },
        });
      }
      if (url.startsWith('/api/rooms/')) return refuse?.() ?? json(200, {});
      if (url === '/api/command') {
        return json(200, { result: { answer: 'admitted', receipt: { command: 'c', step: 1 } } });
      }
      if (url === '/api/sessions') return json(200, { result: { cursor: 'start', sessions: views } });
      if (url.endsWith('/turns')) return json(200, { cursor: 'start', turns: [] });
      if (url.startsWith('/api/needs-you')) {
        return json(200, { needs_you: { sources: [], items: needsItems } });
      }
      const routed = outbox.route(url, init);
      return routed ? json(routed.status, routed.body) : json(404, {});
    }),
  );
});

beforeAll(async () => {
  // Load the lazily loaded screen once, so no test waits on its first transform.
  await import('./Room');
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  FakeSource.opened = [];
  useChat.setState({ ...EMPTY_CHATS, ...CHAT_RESET });
  useSession.setState({ auth: { state: 'checking' }, kernel: null });
  useNeedsYou.setState({ view: null, failure: null });
  useRooms.setState({ rooms: {}, posts: {}, drafts: {} });
  window.history.pushState({}, '', '/');
});

const settle = () => new Promise((r) => setTimeout(r, 40));

/** The open stream whose address starts with `url`. */
function source(url: string): FakeSource {
  const s = [...FakeSource.opened].reverse().find((o) => o.readyState !== 2 && o.url.startsWith(url));
  if (!s) throw new Error(`no open stream of ${url}`);
  return s;
}

async function log(entries: readonly WireEntry[]) {
  await act(async () => {
    const s = source('/api/rooms/r1/entries');
    for (const e of entries) s.emit('entry', JSON.stringify(e), String(e.seq));
    await settle();
  });
}

async function kernel(url: string, ...events: Wire[]) {
  await act(async () => {
    source(url).send(...events);
    await settle();
  });
}

async function open(entries: readonly WireEntry[]) {
  window.history.pushState({}, '', '/rooms/r1');
  render(<App />);
  await vi.waitFor(() => {
    source('/api/rooms/r1/entries');
    source('/api/events');
  });
  await log(entries);
  await screen.findByRole('log', { name: 'Room' });
}

/** Entries that come after `entries`. */
const after = (entries: readonly WireEntry[]) => recorder(entries.at(-1)?.seq);

const chip = (handle: string) =>
  within(screen.getByRole('navigation', { name: 'Members' })).getByRole('link', {
    name: new RegExp(`^@${handle}: `),
  });
const press = (name: string | RegExp) => userEvent.click(screen.getByRole('button', { name }));
const room = (what: string) => sent.filter((s) => s.url === `/api/rooms/r1/${what}`).map((s) => s.body);
const commands = () => sent.filter((s) => s.url === '/api/command').map((s) => s.body.command);
const composer = () => screen.getByRole('textbox', { name: 'Message the room' });
const stopCard = () => screen.getByRole('region', { name: 'Start @builder?' });

describe('what a room shows', () => {
  it('draws the whole cycle from its entries and the members’ state alone', async () => {
    await open(cycle().entries);
    const shown = screen.getByRole('log', { name: 'Room' });
    expect(screen.getByRole('heading', { name: 'Kernel network design' })).toBeTruthy();
    for (const text of [
      'Plan the network slice.',
      '@planner pinned Plan r2',
      'supersedes Plan r1',
      'The retry rule is missing.',
      '@builder was started',
      '@codereview joined',
    ]) {
      expect(within(shown).getByText(text), text).toBeTruthy();
    }
    expect(within(shown).getAllByRole('group', { name: 'Message from @reviewer' })).toHaveLength(2);
    expect(screen.getByText('All idle · 3 of 12 agent turns')).toBeTruthy();
    // The room itself is only ever its stream.
    expect(read.filter((url) => url.includes('/api/rooms'))).toEqual([]);
  });

  it('a verdict on an older version is struck through and marked; the current one is not', async () => {
    await open(cycle('stop').entries);
    const row = (title: string) => screen.getByText(title).closest('[role="note"]') as HTMLElement;
    expect(row('@reviewer on Plan r1').dataset.stale).toBe('true');
    expect(row('@reviewer on Plan r1').textContent).toContain('changesstale · Plan r2 supersedes');
    expect(row('@reviewer on Plan r2').dataset.stale).toBe('false');
    expect(row('@reviewer on Plan r2').textContent).toContain('approve');
    expect(row('@reviewer on Plan r2').textContent).toContain('publisher @planner (claude) · independent: not known');
  });

  it('a verdict on something not in the log says that, and not that it was replaced', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const { entries } = cycle('stop');
    const r = after(entries);
    r.add('reviewer', 'verdict', { pin: 999, verdict: 'approve', family: 'gpt', independent: { answer: 'unknown' } });
    await open([...entries, ...r.entries]);
    const row = screen.getByText('@reviewer on something not in the log').closest('[role="note"]') as HTMLElement;
    expect(row.dataset.stale).toBe('false');
    expect(row.textContent).not.toContain('replaced');
  });

  it('a reconnecting client shows the same room from its cursor', async () => {
    const { entries } = cycle();
    await open(entries);
    const whole = screen.getByRole('log').innerHTML;
    cleanup();
    FakeSource.opened = [];
    useRooms.setState({ rooms: {} });

    await open(entries.slice(0, 12));
    expect(screen.getByRole('log').innerHTML).not.toBe(whole);
    await act(async () => {
      source('/api/rooms/r1/entries').closeFromServer();
      await settle();
    });
    await vi.waitFor(() => source('/api/rooms/r1/entries?after=12'), { timeout: 3000 });
    await log(entries.slice(11));
    expect(screen.getByRole('log').innerHTML).toBe(whole);
  });

  it('names an entry this client does not know', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const r = recorder();
    r.status('opened', { name: 'Room', budget: 12 }, 'owner');
    r.add('room', 'poll');
    await open(r.entries);
    expect(screen.getByText(/An entry this version of Mitzo does not know \(.*poll.*\)/)).toBeTruthy();
  });

  it('says why a turn ended without a post, and links to that member’s chat', async () => {
    const { entries } = cycle('go');
    const r = after(entries);
    r.status('turn_ended', { handle: 'builder', how: 'no_post', turn: TURN_1 });
    await open([...entries, ...r.entries]);
    const line = screen.getByText('@builder finished without posting').closest('[role="note"]') as HTMLElement;
    expect(within(line).getByRole('link', { name: 'Open its chat' }).getAttribute('href')).toBe(
      `/chats/${SESSIONS.builder}`,
    );
  });
});

describe('the members', () => {
  it('show working, stopping, unavailable and a recovery hold from the kernel’s state', async () => {
    views = members({
      planner: running,
      reviewer: { state: 'stopping' },
      codereview: { state: 'unavailable', unavailable_reason: 'not_quiesced' },
    });
    needsItems = [recoveryHoldItem(SESSIONS.builder)];
    await open(cycle().entries);
    expect(chip('planner').textContent).toContain('Working');
    expect(chip('reviewer').textContent).toContain('Stopping');
    expect(chip('codereview').textContent).toContain('Unavailable');
    await vi.waitFor(() => expect(chip('builder').textContent).toContain('Recovery hold'));
  });

  it('show blocked, and why in the log', async () => {
    needsItems = [
      { ...recoveryHoldItem(SESSIONS.reviewer), kind: 'model_access', reason: 'session_budget', detail: {} },
    ];
    await open(cycle('stop').entries);
    await vi.waitFor(() => expect(chip('reviewer').textContent).toContain('Blocked'));
    const needs = screen.getByRole('region', { name: '@reviewer needs you' });
    expect(needs.textContent).toContain('spent its budget');
  });

  it('follow the kernel’s events as they come', async () => {
    await open(cycle('go').entries);
    expect(chip('builder').textContent).not.toContain('Working');
    const s = script(SESSIONS.builder, 100, 10);
    await kernel('/api/events?after=start', s.ev('turn.started', prompt(TURN_1, 'x', 'agent:12')));
    expect(chip('builder').textContent).toContain('Working');
  });

  it('an approval is answered in the room, with the chat’s own card', async () => {
    views = members({ builder: { awaiting_approval: true, ...running } });
    needsItems = [approvalItem(SESSIONS.builder)];
    await open(cycle('go').entries);
    const own = `/api/events?after=start&session=${SESSIONS.builder}`;
    await vi.waitFor(() => source(own));
    await kernel(own, ...waitingSession(script(SESSIONS.builder)));
    const needs = screen.getByRole('region', { name: '@builder needs you' });
    await userEvent.click(within(needs).getByRole('button', { name: 'Approve' }));
    expect(commands()).toEqual([
      expect.objectContaining({ method: 'op.approve', session: SESSIONS.builder, op: 'g1.1', approval: '1' }),
    ]);
  });

  it('decision 14: the chips are the only list of agents, and each opens its chat', async () => {
    await open(cycle().entries);
    const chips = within(screen.getByRole('navigation', { name: 'Members' })).getAllByRole('link');
    expect(chips.map((c) => c.getAttribute('href'))).toEqual(Object.values(SESSIONS).map((s) => `/chats/${s}`));
    expect(screen.queryByRole('button', { name: /agents/i })).toBeNull();
  });
});

describe('writing to the room', () => {
  it('sends the members picked, never the names in the text', async () => {
    await open(cycle().entries);
    await userEvent.type(composer(), 'As @planner said, ship it');
    expect(screen.getByText('No mention')).toBeTruthy();
    await press('Send message');
    expect(room('posts')).toEqual([
      { id: expect.any(String), text: 'As @planner said, ship it', mentions: [] },
    ]);
  });

  it('a name typed after @ offers the members it matches, and picking one takes it from the text', async () => {
    await open(cycle().entries);
    await userEvent.type(composer(), 'Look again @re');
    const picker = screen.getByRole('group', { name: 'Who gets this message' });
    expect(within(picker).getAllByRole('button').map((b) => b.getAttribute('aria-label'))).toEqual(['@reviewer']);
    await press('@reviewer');
    expect(screen.getByText('To @reviewer')).toBeTruthy();
    await press('Choose who gets this message');
    await press('@planner');
    await press('Send message');
    expect(room('posts')).toEqual([
      { id: expect.any(String), text: 'Look again ', mentions: ['reviewer', 'planner'] },
    ]);
    // Shown at once, and once only when the log has it.
    expect(screen.getAllByText('Look again')).toHaveLength(1);
    const r = after(cycle().entries);
    r.say('owner', 'Look again ', ['reviewer', 'planner'], { post: room('posts')[0].id });
    await log(r.entries);
    expect(screen.getAllByText('Look again')).toHaveLength(1);
    expect(composer()).toHaveProperty('value', '');
  });

  it('picking a member leaves the field focused, and the picker open for the next', async () => {
    await open(cycle().entries);
    await userEvent.type(composer(), 'Look again ');
    await press('Choose who gets this message');
    expect(document.activeElement).toBe(composer());
    await press('@planner');
    expect(document.activeElement).toBe(composer());
    await press('@builder');
    expect(screen.getByText('To @planner, @builder')).toBeTruthy();
    await press('All');
    expect(screen.getByText('To @planner, @reviewer, @builder, @codereview')).toBeTruthy();
    await press('All');
    expect(screen.getByText('No mention')).toBeTruthy();
  });

  it('says who works, where their last message is, and that they go on when others are mentioned', async () => {
    views = members({ reviewer: running });
    await open(cycle().entries);
    expect(screen.getByText('@reviewer working · 3 of 12 agent turns')).toBeTruthy();
    const posts = screen.getAllByRole('group', { name: 'Message from @reviewer' });
    expect(posts.map((p) => p.textContent?.includes('Working…'))).toEqual([false, true]);
    await userEvent.type(composer(), 'Look again @pla');
    await press('@planner');
    expect(screen.getByText('To @planner · others continue')).toBeTruthy();
  });

  it('a refused message says so, and goes back to the composer with its recipients', async () => {
    await open(cycle().entries);
    refuse = () => json(409, { gateway: { code: 'room_closed' } });
    await userEvent.type(composer(), 'Go on @pla');
    await press('@planner');
    await press('Send message');
    await press('Edit it');
    expect(composer()).toHaveProperty('value', 'Go on ');
    expect(screen.getByText('To @planner')).toBeTruthy();
  });

  it('a message the gateway has accepted does not go back to Sending while the log has no entry of it', async () => {
    await open(cycle().entries);
    await userEvent.type(composer(), 'Go on');
    await press('Send message');
    expect(await screen.findByText('Sent, not in the room yet')).toBeTruthy();
    expect(screen.queryByText('Sending')).toBeNull();
    const r = after(cycle().entries);
    r.say('owner', 'Go on', undefined, { post: room('posts')[0].id });
    await log(r.entries);
    expect(screen.queryByText('Sent, not in the room yet')).toBeNull();
  });

  it('a closed room takes no message', async () => {
    const { entries } = cycle();
    const r = after(entries);
    r.status('closed', {}, 'owner');
    await open([...entries, ...r.entries]);
    expect(composer()).toHaveProperty('disabled', true);
    expect(screen.queryByRole('button', { name: 'Stop members or the room' })).toBeNull();
  });
});

describe('stopping (decision 11)', () => {
  it('the composer’s Stop cancels the current turns, and nothing else', async () => {
    views = members({ planner: running, builder: running });
    await open(cycle().entries);
    await press('Stop talking');
    expect(commands()).toEqual([
      expect.objectContaining({ method: 'turn.cancel', session: SESSIONS.planner, turn: TURN_1 }),
      expect.objectContaining({ method: 'turn.cancel', session: SESSIONS.builder, turn: TURN_1 }),
    ]);
    expect(room('stop')).toEqual([]);
  });

  it('is offered only while an agent works', async () => {
    await open(cycle().entries);
    expect(screen.queryByRole('button', { name: 'Stop talking' })).toBeNull();
  });

  it('the header’s Stop stops one member or the whole room', async () => {
    await open(cycle().entries);
    const restarts = (body: Body) =>
      (body.commands as { command: Body }[]).map((c) => [c.command.method, c.command.session]);
    await press('Stop members or the room');
    await press('Stop @builder');
    await press('Stop members or the room');
    await press('Stop the room');
    const [one, all] = room('stop');
    expect(one.members).toEqual(['builder']);
    expect(restarts(one)).toEqual([['session.restart', SESSIONS.builder]]);
    expect(all.members).toEqual(Object.keys(SESSIONS));
    expect(restarts(all)).toEqual(Object.values(SESSIONS).map((s) => ['session.restart', s]));
    expect(commands()).toEqual([]);
  });
});

describe('a held room', () => {
  /** The budget is used, and one message waits. */
  function budgetUsed() {
    const c = cycle('go');
    c.delivery(c.say('builder', 'Ready for a look.', 'reviewer', { cites: c.at.plan2 }), 'reviewer', 'waiting');
    const hold = c.status('hold', { reason: 'turn_budget' });
    return { entries: c.entries, hold };
  }

  it('decision 12: Drop is beside Continue, and asks first', async () => {
    const { entries, hold } = budgetUsed();
    await open(entries);
    expect(screen.getByText('Turn budget used · 1 of 12')).toBeTruthy();
    const held = within(screen.getByRole('group', { name: 'The room is held' }));
    expect(held.getAllByRole('button').map((b) => b.textContent)).toEqual(['Continue', 'Drop']);
    await userEvent.click(composer());
    await press('Drop');
    // The tap leaves the keyboard up, so nothing moves under the finger.
    expect(document.activeElement).toBe(composer());
    expect(room('taps')).toEqual([]);
    expect(held.getByText('Drop the 1 waiting message?')).toBeTruthy();
    await press('Keep them');
    expect(room('taps')).toEqual([]);
    await press('Drop');
    await press('Drop them');
    expect(room('taps')).toEqual([{ id: expect.any(String), hold, tap: 'drop' }]);
  });

  it('a stop shows what is to be started, its review and its source, and Go answers it', async () => {
    const { entries } = cycle('stop');
    await open(entries);
    const card = within(stopCard());
    expect(card.getByRole('heading').textContent).toBe('Start @builder on Plan r2?');
    expect(stopCard().textContent).toContain('approved by @reviewer (gpt) · independent: not known');
    expect(stopCard().textContent).toContain('CitedPlan r2 · current, not superseded');
    expect(stopCard().textContent).toContain('Published by@planner (claude)');
    expect(screen.getByText('Held · answer the stop')).toBeTruthy();
    expect(card.getAllByRole('button').map((b) => b.textContent)).toEqual(['Go', 'Not yet', 'Drop']);
    await userEvent.click(card.getByRole('button', { name: 'Go' }));
    expect(room('taps')).toEqual([{ id: expect.any(String), hold: entries.at(-1)?.seq, tap: 'go' }]);
    // The card is answered when the log says so, on this device or another.
    expect(card.getByRole('button', { name: 'Go' })).toBeTruthy();
    await log(cycle('go').entries.slice(entries.length));
    expect(card.queryByRole('button')).toBeNull();
    expect(stopCard().textContent).toContain('Go · you started @builder');
  });

  it('decision 13: the owner’s mention goes through while a stop is open, which stays open and says started', async () => {
    const { entries } = cycle('stop');
    await open(entries);
    expect(stopCard().textContent).toContain('not started');
    await userEvent.type(composer(), 'Start with the tests @bu');
    await press('@builder');
    await press('Send message');
    expect(room('posts')).toEqual([expect.objectContaining({ mentions: ['builder'] })]);
    const r = after(entries);
    const said = r.say('owner', 'Start with the tests ', 'builder', { post: room('posts')[0].id });
    r.delivery(said, 'builder', 'outcome', { reason: 'turn' });
    r.status('member_started', { handle: 'builder', started: true, cause: said });
    await log(r.entries);
    expect(within(stopCard()).getByRole('button', { name: 'Go' })).toBeTruthy();
    expect(stopCard().textContent).toContain('· started');
    expect(stopCard().textContent).not.toContain('not started');
  });

  it.each([
    ['agent', 'Agent · not started in this room', 'It asks you before it opens a pull request. Only you merge.'],
    ['auto', 'Auto · not started in this room', 'In Auto it opens pull requests without asking you. Only you merge.'],
  ])('decision 17: in %s, says who opens pull requests', async (mode, name, told) => {
    views = members({ builder: { mode } });
    await open(cycle('stop').entries);
    expect(stopCard().textContent).toContain(name);
    expect(stopCard().textContent).toContain(told);
  });
});

it('decision 16: a pull request has a line in the header and an entry for each change', async () => {
  const { entries } = cycle();
  await open(entries);
  const header = screen.getByRole('banner');
  expect(within(header).getByText('PR 31 · changes requested')).toBeTruthy();
  const r = after(entries);
  const last = entries.at(-1)!;
  r.status('pull_request', { repository: last.repository, number: 31, head: last.head, state: 'merged' });
  await log(r.entries);
  expect(within(header).queryByText('PR 31 · changes requested')).toBeNull();
  expect(within(header).getByText('PR 31 · merged')).toBeTruthy();
  const shown = within(screen.getByRole('log'));
  expect(shown.getByText('PR 31 · changes requested')).toBeTruthy();
  expect(shown.getByText('PR 31 · merged')).toBeTruthy();
  // And its card, with the state now.
  const card = shown.getByRole('region', { name: 'Pull request 31' });
  expect(card.textContent).toContain('Add the retry rule');
  expect(card.textContent).toContain('merged');
  expect(card.textContent).not.toContain('changes requested');
});

it('the card of an older pull request pin keeps its own head, and says it is stale', async () => {
  const { entries } = cycle();
  await open(entries);
  const cards = () => screen.getAllByRole('region', { name: 'Pull request 31' }).map((c) => c.textContent);
  expect(cards()[0]).toContain('head 1a2b3c4');
  expect(cards()[0]).not.toContain('stale');

  // Its head moves: what the gate says now is of the new head.
  const r = after(entries);
  const pinned = entries.filter((e) => e.kind === 'pin').at(-1)!;
  const { repository } = entries.at(-1)!;
  r.status('pull_request', { repository, number: 31, head: SHA_2, state: 'open', gate: 'checks green' });
  await log(r.entries);
  expect(cards()[0]).toContain('head 1a2b3c4');
  expect(cards()[0]).toContain('stale · its head has moved');
  expect(cards()[0]).toContain('Now at head 9f8e7d6 · checks green');

  // The new head is pinned: each card is of its own.
  const again = after(r.entries);
  again.add('builder', 'pin', {
    object: { type: 'pr', repository, number: 31, head: SHA_2 },
    title: 'Add the retry rule',
    supersedes: pinned.seq,
    publishers: [],
  });
  await log(again.entries);
  const [old, current] = cards();
  expect(old).toContain('stale · pinned again at head 9f8e7d6');
  expect(current).toContain('head 9f8e7d6');
  expect(current).not.toContain('stale');
  expect(current).not.toContain('Now at');
});

it('the pins line opens every version, with what was said of each', async () => {
  await open(cycle().entries);
  await press('Pins · Plan r2 approved · Retry rule · 1a2b3c4 approved');
  const sheet = within(screen.getByRole('dialog', { name: 'Pins and verdicts' }));
  expect(sheet.getAllByRole('heading', { level: 3 }).map((h) => h.textContent)).toEqual(['Plan', 'Code', 'Pull request']);
  const old = sheet.getByText('Plan r1').closest('[data-stale]') as HTMLElement;
  expect(old.dataset.stale).toBe('true');
  expect(old.textContent).toContain('stale · Plan r2 supersedes');
  expect(old.textContent).toContain('@reviewer (gpt) changes');
  expect(sheet.getByText('Plan r2 · current')).toBeTruthy();
  await userEvent.click(sheet.getByRole('button', { name: 'Done' }));
  expect(screen.queryByRole('dialog')).toBeNull();
});

it('stays at the end when a card opens in it later, and not for a reader who has gone up', async () => {
  views = members({ builder: { awaiting_approval: true, ...running } });
  await open(cycle('go').entries);
  const shown = screen.getByRole('log', { name: 'Room' });
  Object.defineProperty(shown, 'scrollHeight', { configurable: true, value: 900 });
  const own = `/api/events?after=start&session=${SESSIONS.builder}`;
  await vi.waitFor(() => source(own));
  await kernel(own, ...waitingSession(script(SESSIONS.builder)));
  expect(within(shown).getByRole('button', { name: 'Approve' })).toBeTruthy();
  expect(shown.scrollTop).toBe(900);

  shown.scrollTop = 100;
  fireEvent.scroll(shown);
  const r = after(cycle('go').entries);
  r.say('builder', 'Built.');
  await log(r.entries);
  expect(shown.scrollTop).toBe(100);
});

it('stays at the end when a scroll event comes as the composer takes some of its height', async () => {
  await open(cycle('go').entries);
  const shown = screen.getByRole('log', { name: 'Room' });
  Object.defineProperty(shown, 'scrollHeight', { configurable: true, value: 900 });
  const r = after(cycle('go').entries);
  r.say('builder', 'Built.');
  await log(r.entries);
  expect(shown.scrollTop).toBe(900);

  // 50 more to scroll, and the reader has not moved.
  Object.defineProperty(shown, 'scrollHeight', { configurable: true, value: 950 });
  fireEvent.scroll(shown);
  const more = after(r.entries);
  more.say('planner', 'Noted.');
  await log(more.entries);
  expect(shown.scrollTop).toBe(950);
});

it('a message that points at another shows it, and goes to it', async () => {
  const { entries, at } = cycle();
  const r = after(entries);
  r.say('owner', 'Is this still so?', 'planner', { link: at.start, post: 'p9' });
  await open([...entries, ...r.entries]);
  const scrolled = vi.fn();
  document.getElementById(`entry-${at.start}`)!.scrollIntoView = scrolled;
  await press('About @reviewer: “Implement plan r2.”');
  expect(scrolled).toHaveBeenCalled();
});

it('the log and the composer say nothing while the room is still read', async () => {
  window.history.pushState({}, '', '/rooms/r1');
  render(<App />);
  expect(await screen.findByText('Loading this room…')).toBeTruthy();
  expect(screen.queryByRole('textbox')).toBeNull();
});
