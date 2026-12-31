// The Pipelines tab end to end through the client (docs/mvp.md line 6.1a): the
// real app and stores, with the gateway's answers and its event stream played
// by the test. No model is called: a run is what the gateway says is one.

import { act, cleanup, render, screen, within } from '@testing-library/react';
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
  proposed,
  script,
  TURN_1,
  TURN_2,
  wireView,
  type Wire,
} from '../data/chat/test-fixtures';
import type { NeedsYouItem } from '../data/gateway';
import { unavailableItem, unknownItem } from '../data/needs-you/test-fixtures';
import { useNeedsYou } from '../data/needs-you/store';
import { useSession } from '../data/store';

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });

const SERVICE = 'service:maintenance';
const NOW = 1_796_950_600_000;

/** The memory-maintenance run, as the gateway reads it. */
const maintenance = (over: Record<string, unknown> = {}) =>
  wireView('4', {
    name: 'Read request 12',
    name_source: 'first_input',
    run: { service: 'maintenance' },
    last_activity_at: NOW - 5 * 60_000,
    budget: 64,
    spent: 12,
    ...over,
  });

const chat = () =>
  wireView('1', { name: 'My chat', name_source: 'first_input', last_input_at: 5, last_activity_at: 9 });

let commands: Record<string, unknown>[];
let views: ReturnType<typeof wireView>[];
let listCursor: string;
let outbox: FakeOutbox;
let needsItems: NeedsYouItem[];

beforeEach(() => {
  commands = [];
  views = [chat(), maintenance()];
  listCursor = 'start';
  outbox = new FakeOutbox();
  needsItems = [];
  vi.spyOn(Date, 'now').mockReturnValue(NOW);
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
      if (url === '/api/command') {
        commands.push(JSON.parse(String(init?.body)).command);
        return json(200, { result: { answer: 'admitted', receipt: { command: 'c', step: 1 } } });
      }
      if (url === '/api/sessions') {
        return json(200, { result: { cursor: listCursor, sessions: views } });
      }
      if (/^\/api\/sessions\/[^/]+\/turns$/.test(url)) {
        return json(200, { cursor: listCursor, turns: [] });
      }
      const one = /^\/api\/sessions\/(.+)$/.exec(url);
      if (one) {
        const session = views.find((v) => v.session === one[1]);
        return session
          ? json(200, { result: { cursor: listCursor, session } })
          : json(404, { refused: { code: 'unknown_session' } });
      }
      if (url.startsWith('/api/needs-you')) {
        return json(200, { needs_you: { sources: [], items: needsItems } });
      }
      const routed = outbox.route(url, init);
      return routed ? json(routed.status, routed.body) : json(404, {});
    }),
  );
});

beforeAll(async () => {
  // Load the lazily loaded screens once, so no test waits on their first transform.
  await Promise.all([import('./Pipelines'), import('./Run'), import('./Chats'), import('./Chat'), import('./More')]);
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  FakeSource.opened = [];
  useChat.setState({ ...EMPTY_CHATS, ...CHAT_RESET });
  useSession.setState({ auth: { state: 'checking' }, kernel: null });
  useNeedsYou.setState({ view: null, failure: null });
  window.history.pushState({}, '', '/');
});

/** Opens the app at `path`, once the sessions are read and followed. */
async function open(path: string) {
  window.history.pushState({}, '', path);
  render(<App />);
  await vi.waitFor(() =>
    expect(FakeSource.opened.map((s) => s.url)).toContain(`/api/events?after=${listCursor}`),
  );
}

const settle = () => new Promise((r) => setTimeout(r, 20));

/** Sends events on every open stream that carries them: the list's, and the session's own. */
async function events(...all: Wire[]) {
  await act(async () => {
    for (const s of FakeSource.opened.filter((o) => o.readyState !== 2)) s.send(...all);
    await settle();
  });
}

/** Opens the maintenance run with `all` in its log. */
async function openRun(...all: Wire[]) {
  await open('/pipelines/4');
  await vi.waitFor(() =>
    expect(FakeSource.opened.map((s) => s.url)).toContain('/api/events?after=start&session=4'),
  );
  await events(...all);
}

/** A run with a turn in progress. */
function working() {
  const s = script('4');
  return {
    s,
    log: [
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'Read request 12', SERVICE)),
      s.ev('turn.content', assistant(TURN_1, 'Reading it now.')),
    ],
  };
}

describe('the Pipelines tab', () => {
  it('lists a service’s runs with their state, last activity and budget, and the chat list does not', async () => {
    await open('/chats');
    expect(await screen.findByRole('link', { name: 'Open My chat' })).toBeInTheDocument();
    expect(screen.queryByRole('link', { name: 'Open Read request 12' })).toBeNull();

    await userEvent.click(screen.getByRole('link', { name: 'More' }));
    await userEvent.click(await screen.findByRole('link', { name: 'Pipelines' }));
    const runs = await screen.findByRole('region', { name: 'Runs' });
    const row = within(runs).getByRole('link', { name: 'Open Read request 12' });
    expect(row).toHaveTextContent('Idle');
    expect(row).toHaveTextContent('5m ago');
    expect(row).toHaveTextContent('maintenance · 12 of 64 requests used');
    expect(screen.queryByRole('link', { name: 'Open My chat' })).toBeNull();
  });

  it('puts the runs that need the owner first and the closed ones behind a button', async () => {
    views = [
      maintenance(),
      maintenance({ session: '5', name: 'Stuck', state: 'unavailable', unavailable_reason: 'not_quiesced' }),
      maintenance({ session: '6', name: 'Old', state: 'closed' }),
      maintenance({ session: '7', name: 'Newest', last_activity_at: NOW }),
    ];
    await open('/pipelines');
    const needs = await screen.findByRole('region', { name: 'Needs you' });
    expect(within(needs).getByRole('link', { name: 'Open Stuck' })).toHaveTextContent(
      'Could not be shown stopped',
    );
    const runs = screen.getByRole('region', { name: 'Runs' });
    expect(within(runs).getAllByRole('link').map((l) => l.getAttribute('aria-label'))).toEqual([
      'Open Newest',
      'Open Read request 12',
    ]);
    await userEvent.click(screen.getByRole('button', { name: 'Show closed (1)' }));
    expect(screen.getByRole('link', { name: 'Open Old' })).toHaveTextContent('Closed');
  });

  it('follows a run as it works, and says when there is none', async () => {
    views = [];
    listCursor = 'c1.50.0';
    await open('/pipelines');
    expect(await screen.findByText('No background runs.')).toBeInTheDocument();
    // A run starts: its first input makes the client read the session.
    views = [maintenance({ last_activity_at: NOW })];
    listCursor = 'c1.55.0';
    const s = script('4', 50);
    await events(
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'Read request 12', SERVICE)),
    );
    const row = await screen.findByRole('link', { name: 'Open Read request 12' });
    await events(
      s.ev('budget.count', { day: '2026-12-10', unit: 'requests', session_count: 16, day_count: 40 }),
      s.ev('budget.session', { unit: 'requests', value: 80 }),
    );
    expect(row).toHaveTextContent('maintenance · 16 of 80 requests used');
  });
});

describe('a run', () => {
  it('opens its transcript to read, with no way to write in it', async () => {
    await open('/pipelines');
    await userEvent.click(await screen.findByRole('link', { name: 'Open Read request 12' }));
    await vi.waitFor(() =>
      expect(FakeSource.opened.map((s) => s.url)).toContain('/api/events?after=start&session=4'),
    );
    await events(...working().log);
    const log = await screen.findByRole('log', { name: 'Conversation' });
    expect(within(log).getByLabelText('From maintenance')).toHaveTextContent('Read request 12');
    expect(within(log).getByLabelText('Message from Mitzo')).toHaveTextContent('Reading it now.');
    expect(screen.getByText(/maintenance · 12 of 64 requests used/)).toBeInTheDocument();
    expect(screen.queryByRole('textbox')).toBeNull();
    expect(screen.queryByRole('combobox')).toBeNull();
    await userEvent.click(screen.getByRole('link', { name: 'Back to pipelines' }));
    expect(await screen.findByRole('heading', { name: 'Pipelines' })).toBeInTheDocument();
  });

  it('stops the running turn, says the service can start another, and can stop everything', async () => {
    const { s, log } = working();
    await openRun(...log);
    await userEvent.click(await screen.findByRole('button', { name: 'Stop' }));
    await vi.waitFor(() => expect(outbox.of('stop')).toHaveLength(1));
    const stop = outbox.of('stop')[0].body as { session: string; commands: { command: unknown }[] };
    expect(stop.session).toBe('4');
    expect(stop.commands.map((c) => c.command)).toEqual([
      { method: 'turn.cancel', session: '4', turn: TURN_1 },
    ]);
    const status = await screen.findByRole('region', { name: 'Stop' });
    expect(status).toHaveTextContent(
      'Stopped for now. The hold does not reach maintenance: it can start another turn here.',
    );
    expect(status).not.toHaveTextContent('nothing from other chats or services');
    await events(s.ev('turn.ended', { turn: TURN_1, reason: 'cancelled' }));
    expect(screen.queryByRole('button', { name: 'Stop' })).toBeNull();
    await userEvent.click(within(status).getByRole('button', { name: 'Stop everything' }));
    await vi.waitFor(() => expect(outbox.of('stop')).toHaveLength(2));
  });

  it('answers an approval and offers the recovery controls Needs you has', async () => {
    needsItems = [unknownItem('4', 'g1.9'), unavailableItem('4', 8), unknownItem('1')];
    const { s, log } = working();
    await openRun(
      ...log,
      s.ev('op.proposed', proposed('g1.1', TURN_1, 'Bash', { command: 'ls' })),
      s.ev('op.awaiting_approval', { op: 'g1.1', approval: '3', expires_at: NOW + 1, shown: [] }),
    );
    const card = await screen.findByRole('region', { name: 'Approval required' });
    await userEvent.click(within(card).getByRole('button', { name: 'Approve' }));
    const needs = await screen.findByRole('region', { name: 'Needs you in this chat' });
    expect(within(needs).getAllByRole('listitem')).toHaveLength(2);
    await userEvent.click(within(needs).getByRole('button', { name: 'Acknowledge' }));
    await userEvent.click(within(needs).getByRole('button', { name: 'Retry' }));
    expect(commands).toEqual([
      { method: 'op.approve', session: '4', op: 'g1.1', approval: '3' },
      { method: 'op.acknowledge', session: '4', op: 'g1.9' },
      { method: 'session.retry_containment', session: '4', expect: 8 },
    ]);
  });

  it('becomes a chat as soon as the owner writes in it, from any device', async () => {
    const { s, log } = working();
    await openRun(...log);
    expect(await screen.findByRole('log', { name: 'Conversation' })).toBeInTheDocument();
    views = [chat(), maintenance({ last_input_at: NOW, run: undefined })];
    listCursor = 'c1.90.0';
    await events(
      s.ev('turn.ended', { turn: TURN_1, reason: 'completed' }),
      s.ev('turn.started', prompt(TURN_2, 'What did you find?')),
    );
    expect(await screen.findByRole('textbox', { name: 'Message Mitzo' })).toBeInTheDocument();
    expect(window.location.pathname).toBe('/chats/4');
    await userEvent.click(screen.getByRole('link', { name: 'Back to chats' }));
    expect(await screen.findByRole('link', { name: 'Open Read request 12' })).toBeInTheDocument();
  });

  it('a run opened straight from another starts with its own scroll position and folds', async () => {
    views = [maintenance(), maintenance({ session: '5', name: 'Other run' })];
    const move = (path: string) =>
      act(async () => {
        window.history.pushState({}, '', path);
        window.dispatchEvent(new PopStateEvent('popstate'));
        await settle();
      });
    await openRun(...working().log);
    const s = script('5');
    await move('/pipelines/5');
    await events(
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_2, 'Check the index', SERVICE)),
    );
    // Both are read by now, so the page goes from one to the other in one step.
    const other = (await screen.findByText('Check the index')).closest('.chat-messages');
    expect(other).not.toBeNull();
    await move('/pipelines/4');
    const first = (await screen.findByText('Reading it now.')).closest('.chat-messages');
    expect(first).not.toBe(other);
  });

  it('a chat is never shown as a run, though a service wrote in it first', async () => {
    // What the gateway answers for a chat the owner opened in the application.
    views = [wireView('1', { name: 'Reminder', name_source: 'first_input', last_activity_at: 9 })];
    await open('/pipelines/1');
    expect(await screen.findByRole('textbox', { name: 'Message Mitzo' })).toBeInTheDocument();
    expect(window.location.pathname).toBe('/chats/1');
  });
});
