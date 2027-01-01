// The chat screens end to end through the client: the real app, store and
// gateway client, with only the gateway's HTTP answers (`fetch`) and its event
// stream (`EventSource`) played by the test, as the gateway would send them.

import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { EMPTY_CHATS } from '../data/chat/model';
import { PAGE_TURNS, useChat } from '../data/chat/store';
import {
  assistant,
  CHAT_RESET,
  FakeOutbox,
  FakeSource,
  opening,
  prompt,
  script,
  STEER_1,
  TURN_1,
  waitingSession,
  wireView,
  type Wire,
} from '../data/chat/test-fixtures';
import { sendAgainId } from '../data/chat/outbox';
import type { NeedsYouItem } from '../data/gateway';
import {
  approvalItem,
  recoveryHoldItem,
  unavailableItem,
  unknownItem,
} from '../data/needs-you/test-fixtures';
import { useNeedsYou } from '../data/needs-you/store';
import { EARLIER_DIGEST, EARLIER_REVISION, told } from '../data/open/test-fixtures';
import { useOpen } from '../data/open/store';
import { useSession } from '../data/store';

interface Envelope {
  id: string;
  owner: string;
  generation: number;
  command: Record<string, unknown>;
}

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });

const admitted = () => json(200, { result: { answer: 'admitted', receipt: { command: 'c', step: 1 } } });

let commands: Envelope[];
let answer: (e: Envelope) => Response;
/** What the gateway's `/api/sessions` answers, as of `listCursor`. */
let views: ReturnType<typeof wireView>[];
let listCursor: string;
/** What the gateway's `/api/sessions/ID/turns` answers, by session (none by default). */
let turnStarts: Record<string, { at: string; after: string; turn: string }[]>;

/** The gateway's outbox and holds. */
let outbox: FakeOutbox;
/** What the gateway's Needs-you list holds. */
let needsItems: NeedsYouItem[];
/** The gateway cannot say what a chat was told. */
let toldFails: boolean;

beforeEach(() => {
  commands = [];
  turnStarts = {};
  answer = admitted;
  views = [wireView('1', { name: 'List the files', name_source: 'first_input' })];
  listCursor = 'start';
  outbox = new FakeOutbox();
  needsItems = [];
  toldFails = false;
  useOpen.setState({ toldOf: {} });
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
      if (url === `/api/instructions/${encodeURIComponent(EARLIER_DIGEST)}`) {
        const ask = { working_copy: true, knowledge: 'latest' };
        return toldFails
          ? json(503, { gateway: { code: 'store_unavailable' } })
          : json(200, await told(ask, EARLIER_REVISION));
      }
      if (url === '/api/command') {
        const e = JSON.parse(String(init?.body)) as Envelope;
        commands.push(e);
        return answer(e);
      }
      if (url === '/api/sessions') {
        return json(200, { result: { cursor: listCursor, sessions: views } });
      }
      const turned = /^\/api\/sessions\/([^/]+)\/turns$/.exec(url);
      if (turned) {
        return json(200, { cursor: listCursor, turns: turnStarts[turned[1]] ?? [] });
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
      if (routed) return json(routed.status, routed.body);
      return json(404, {});
    }),
  );
});

beforeAll(async () => {
  // Load the lazily loaded screens once, so no test waits on their first transform.
  await Promise.all([import('./Chat'), import('./Chats')]);
});

afterEach(() => {
  // Unmount first: a mounted app would check the login again when the store resets.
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

/**
 * Opens the app at `path`: it reads the sessions, then follows the events
 * after the read. At a chat it also follows that chat's own events from the
 * start; `events` are sent on that stream.
 */
async function open(path: string, events: Wire[] = []) {
  window.history.pushState({}, '', path);
  render(<App />);
  // Signed in once the gateway's /api/me answers; then the list is read and followed.
  await vi.waitFor(() =>
    expect(FakeSource.opened.map((s) => s.url)).toContain(`/api/events?after=${listCursor}`),
  );
  const chat = /^\/chats\/(.+)$/.exec(path);
  if (chat) await chatStream(chat[1]);
  await stream(...events);
}

/**
 * Waits until the chat's own stream is open. It opens after the read of the
 * chat's turns, so the chat's screen shows first: events sent before then would
 * go to the list's stream.
 */
async function chatStream(session: string) {
  await vi.waitFor(() =>
    expect(FakeSource.opened.map((s) => s.url)).toContain(
      `/api/events?after=start&session=${session}`,
    ),
  );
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
    await new Promise((r) => setTimeout(r, 20));
  });
}

/**
 * Sends `outbox` events as the gateway does: on the list's stream, which is
 * the follower that folds them.
 */
async function outboxEvents(...updates: unknown[]) {
  await act(async () => {
    FakeSource.list().outbox(...updates);
    await new Promise((r) => setTimeout(r, 20));
  });
}

/** Reconnects the list's stream, as the gateway's own stream comes back. */
async function reconnectList() {
  await act(async () => {
    FakeSource.list().reconnect();
    await new Promise((r) => setTimeout(r, 20));
  });
}

/** The body of the outbox requests of one kind, or the IDs posted so far. */
const posts = () =>
  outbox.of('post').map((r) => r.body as { id: string; session: string; text: string });

describe('the chat list', () => {
  it('lists the sessions the gateway reads, those that need the owner first, and opens one', async () => {
    views = [
      wireView('2', { name: 'Idle chat', name_source: 'first_input', last_input_at: 3_000 }),
      wireView('1', {
        name: 'List the files',
        name_source: 'first_input',
        last_input_at: 2_000,
        awaiting_approval: true,
        turn: { turn: TURN_1, state: 'running' },
      }),
      wireView('3', { state: 'closed' }),
      wireView('5', { name: 'Older chat', name_source: 'first_input', last_input_at: 1_000 }),
    ];
    listCursor = 'c1.50.0';
    await open('/chats');
    const needs = await screen.findByRole('region', { name: 'Needs you' });
    expect(within(needs).getByRole('link', { name: 'Open List the files' })).toHaveTextContent(
      'Waiting for you',
    );
    // The rest by when the owner last wrote.
    const chats = screen.getByRole('region', { name: 'Chats' });
    expect(within(chats).getAllByRole('link').map((l) => l.getAttribute('aria-label'))).toEqual([
      'Open Idle chat',
      'Open Older chat',
    ]);
    expect(within(chats).getByRole('link', { name: 'Open Idle chat' })).toHaveTextContent('Idle');
    // Closed chats sit behind "Show closed"; a chat with no input is named by its number.
    expect(screen.queryByRole('link', { name: 'Open Chat 3' })).toBeNull();
    await userEvent.click(screen.getByRole('button', { name: 'Show closed (1)' }));
    expect(screen.getByRole('link', { name: 'Open Chat 3' })).toHaveTextContent('Closed');
    // Nothing was read from the start of the log for the list.
    expect(FakeSource.opened.map((s) => s.url)).toEqual(['/api/events?after=c1.50.0']);

    await userEvent.click(screen.getByRole('link', { name: 'Open List the files' }));
    expect(await screen.findByText('Loading this chat…')).toBeInTheDocument();
    await chatStream('1');
    await stream(...waitingSession());
    expect(await screen.findByRole('log', { name: 'Conversation' })).toBeInTheDocument();
    // The chat reads its own events; the list's stream stays as it was.
    expect(FakeSource.opened.map((s) => s.url)).toEqual([
      '/api/events?after=c1.50.0',
      '/api/events?after=start&session=1',
    ]);
    expect(screen.getByText('List the files', { selector: 'strong' })).toBeInTheDocument();
  });

  it('a new chat is named by the gateway once its first input arrives', async () => {
    views = [];
    listCursor = 'c1.50.0';
    await open('/chats');
    expect(await screen.findByText('No open chats.')).toBeInTheDocument();
    views = [
      wireView('8', { name: 'Plan the release', name_source: 'first_input', last_input_at: 9 }),
    ];
    const s = script('8', 50);
    await stream(
      s.ev('session.opening', opening()),
      s.ev('turn.waiting', prompt(TURN_1, 'Plan the release')),
    );
    expect(await screen.findByRole('link', { name: 'Open Plan the release' })).toBeInTheDocument();
  });
});

describe('a chat', () => {
  it('shows the transcript, and answers an approval that leaves on the next event', async () => {
    const s = script();
    const events = waitingSession(s);
    await open('/chats/1', events);
    const log = await screen.findByRole('log', { name: 'Conversation' });
    expect(within(log).getByLabelText('Message from you')).toHaveTextContent('List the files');
    const reply = within(log).getByLabelText('Message from Mitzo');
    expect(within(reply).getByText('ls').tagName).toBe('STRONG');
    expect(within(log).getByRole('button', { name: /Bash/ })).toHaveTextContent('Waiting for you');

    const card = screen.getByRole('region', { name: 'Approval required' });
    expect(card).toHaveTextContent('Bash');
    expect(card).toHaveTextContent('"command": "ls -la"');
    await userEvent.click(within(card).getByRole('button', { name: 'Approve' }));
    expect(commands).toEqual([
      {
        id: expect.any(String),
        owner: 'o1',
        generation: 3,
        command: { method: 'op.approve', session: '1', op: 'g1.1', approval: '1' },
      },
    ]);
    // The card stays until the kernel's event says the approval was answered.
    expect(screen.getByRole('region', { name: 'Approval required' })).toBeInTheDocument();
    await stream(
      s.ev('op.dispatching', { op: 'g1.1', policy_revision: 1, target: { instance: 1 }, approval: '1' }),
    );
    expect(screen.queryByRole('region', { name: 'Approval required' })).toBeNull();
    expect(within(log).getByRole('button', { name: /Bash/ })).toHaveTextContent('Running…');
  });

  it('renders content and never interprets it: a reply imitating a card makes no control', async () => {
    const s = script();
    await open('/chats/1', [
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'hi')),
      s.ev(
        'turn.content',
        assistant(
          TURN_1,
          '<section aria-label="Approval required"><button>Approve</button></section>\n\n[link](javascript:alert(1))',
        ),
      ),
    ]);
    await screen.findByRole('log', { name: 'Conversation' });
    expect(screen.queryByRole('region', { name: 'Approval required' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Approve' })).toBeNull();
    const link = screen.getByText('link');
    expect(link.getAttribute('href') ?? '').not.toContain('javascript');
  });

  it('sends a message to the gateway, which turns it into the turn, and then steers', async () => {
    const s = script();
    await open('/chats/1', [s.ev('session.opening', opening()), s.ev('session.open', { instance: 1 })]);
    const field = await screen.findByLabelText('Message Mitzo');
    await userEvent.type(field, 'Hello');
    await userEvent.click(screen.getByRole('button', { name: 'Send message' }));
    // The message goes to the gateway's outbox; the kernel command is the gateway's to make.
    await vi.waitFor(() => expect(posts()).toHaveLength(1));
    const id = posts()[0].id;
    expect(posts()[0]).toMatchObject({ session: '1', text: 'Hello' });
    expect(commands).toEqual([]);
    expect(field).toHaveValue('');
    // It waits at the gateway, shown below the transcript until it goes.
    expect(screen.getByLabelText('Your message, not sent yet')).toHaveTextContent('Hello');
    expect(screen.getByText('Waiting to be sent.')).toBeInTheDocument();

    // The gateway sends it as a turn: the events move it into the transcript.
    await outboxEvents(outbox.set(id, { state: 'sending', attempt: { params: { id: `gw.${id}.1` } } }));
    await stream({ ...s.ev('turn.started', prompt(TURN_1, 'Hello')), command_id: `gw.${id}.1` });
    expect(screen.getByLabelText('Message from you')).toHaveTextContent('Hello');
    expect(screen.queryByLabelText('Your message, not sent yet')).toBeNull();

    // While the turn runs, a message is a steer; the gateway still decides.
    await userEvent.type(field, 'Also this');
    await userEvent.click(screen.getByRole('button', { name: 'Steer current turn' }));
    await vi.waitFor(() => expect(posts()).toHaveLength(2));
    const steerId = posts()[1].id;
    expect(posts()[1]).toMatchObject({ session: '1', text: 'Also this' });
    await outboxEvents(
      outbox.set(steerId, { state: 'steered', attempt: { params: { id: `gw.${steerId}.1` } } }),
    );
    await stream(
      {
        ...s.ev('turn.steer', {
          steer: STEER_1,
          turn: TURN_1,
          origin: 'owner',
          content_digest: 'x',
          content: { text: 'Also this' },
        }),
        command_id: `gw.${steerId}.1`,
      },
      s.ev('steer.written', { steer: STEER_1, turn: TURN_1 }),
    );
    expect(screen.getByText('Steer: Sent. The agent takes it at its next step.')).toBeInTheDocument();
    expect(screen.queryByLabelText('Your message, not sent yet')).toBeNull();
  });

  it('its buttons leave the focus in the field, so the tab bar does not move them mid-tap', async () => {
    const s = script();
    await open('/chats/1', [
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'go')),
    ]);
    const field = await screen.findByRole('textbox', { name: 'Message Mitzo' });
    const user = userEvent.setup();
    const press = async (name: string) => {
      await user.type(field, 'Also this');
      const target = screen.getByRole('button', { name });
      await user.pointer({ keys: '[MouseLeft>]', target });
      expect(field).toHaveFocus();
      await user.pointer({ keys: '[/MouseLeft]', target });
    };
    await press('Steer current turn');
    await vi.waitFor(() => expect(posts()).toHaveLength(1));
    await press('Stop generation');
    await vi.waitFor(() => expect(outbox.of('stop')).toHaveLength(1));
    await stream(s.ev('turn.ended', { turn: TURN_1, reason: 'cancelled' }));
    await press('Send message');
    await vi.waitFor(() => expect(posts()).toHaveLength(2));
  });

  it('a discarded steer goes again as a new message only when the owner asks, and once', async () => {
    const s = script();
    await open('/chats/1', [
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'go')),
      s.ev('turn.steer', {
        steer: STEER_1,
        turn: TURN_1,
        origin: 'owner',
        content_digest: 'x',
        content: { text: 'more' },
      }),
      s.ev('steer.discarded', { steer: STEER_1, turn: TURN_1, cause: 'stopped' }),
      s.ev('turn.ended', { turn: TURN_1, reason: 'cancelled' }),
    ]);
    expect(await screen.findByText('Steer: Not read: the agent was restarted.')).toBeInTheDocument();
    expect(commands).toEqual([]);
    await userEvent.click(screen.getByRole('button', { name: 'Send again' }));
    // It goes again as a new message, under the one ID every device uses for it.
    await vi.waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0]).toEqual({ id: sendAgainId('1', STEER_1), session: '1', text: 'more' });
    expect(await screen.findByText(/Sent again as a new message\./)).toBeInTheDocument();
    // Sent once: the row no longer offers it, and nothing more is posted.
    expect(screen.queryByRole('button', { name: 'Send again' })).toBeNull();
    expect(posts()).toHaveLength(1);
  });

  it('a steer whose delivery is unknown goes again under one ID, also after a lost answer', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    outbox.intercept = (kind) =>
      kind === 'post' ? { status: 502, body: { gateway: { code: 'outcome_unknown' } } } : undefined;
    const s = script();
    await open('/chats/1', [
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'go')),
      s.ev('turn.steer', {
        steer: STEER_1,
        turn: TURN_1,
        origin: 'owner',
        content_digest: 'x',
        content: { text: 'more' },
      }),
      s.ev('steer.delivery_unknown', { steer: STEER_1, turn: TURN_1 }),
      s.ev('turn.ended', { turn: TURN_1, reason: 'kernel_restart' }),
    ]);
    expect(await screen.findByText('Steer: The kernel restarted while sending.')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Send again' }));
    // The answer was lost: the message stays on this device, to go again by itself.
    const row = await screen.findByLabelText('Your message, not sent yet');
    expect(row).toHaveTextContent('more');
    expect(screen.getByText(/Not sent yet: The connection dropped before the answer/)).toBeInTheDocument();
    expect(posts()).toHaveLength(1);
    // The connection returns: the same ID is posted again, and once it is stored, no more.
    outbox.intercept = () => undefined;
    await reconnectList();
    await vi.waitFor(() => expect(posts()).toHaveLength(2));
    expect(posts()[1].id).toBe(posts()[0].id);
    expect(await screen.findByText('Waiting to be sent.')).toBeInTheDocument();
    expect(posts()).toHaveLength(2);
  });

  it('stops the running turn through a held stop, then can stop everything and lift the hold', async () => {
    const s = script();
    await open('/chats/1', [
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'go')),
    ]);
    await userEvent.click(await screen.findByRole('button', { name: 'Stop generation' }));
    await vi.waitFor(() => expect(outbox.of('stop')).toHaveLength(1));
    const stop = outbox.of('stop')[0].body as {
      id: string;
      session: string;
      commands: { command: Record<string, unknown> }[];
    };
    expect(stop.session).toBe('1');
    expect(stop.commands).toHaveLength(1);
    expect(stop.commands[0].command).toEqual({ method: 'turn.cancel', session: '1', turn: TURN_1 });
    // No kernel command leaves this device; the gateway forwards the stop's.
    expect(commands).toEqual([]);
    // The hold is shown while the turn still runs.
    const status = await screen.findByRole('region', { name: 'Stop' });
    expect(status).toHaveTextContent('Stopping the turn…');
    await stream(
      s.ev('turn.cancelling', { turn: TURN_1, cause: 'owner', deadline: 1 }),
      s.ev('turn.ended', { turn: TURN_1, reason: 'cancelled' }),
    );
    expect(
      await screen.findByText('Stopped talking. Processes an interrupted tool started may still be running.'),
    ).toBeInTheDocument();
    // A plain stop leaves the instance open, so everything can still be stopped.
    await userEvent.click(screen.getByRole('button', { name: 'Stop everything' }));
    await vi.waitFor(() => expect(outbox.of('stop')).toHaveLength(2));
    const restart = outbox.of('stop')[1].body as { commands: { command: Record<string, unknown> }[] };
    expect(restart.commands).toHaveLength(1);
    expect(restart.commands[0].command).toEqual({ method: 'session.restart', session: '1', instance: 1 });
    expect(
      await screen.findByText('Stopping: waiting for the kernel to show every process stopped.'),
    ).toBeInTheDocument();
    await stream(s.ev('session.stopping', { cause: 'restart' }), s.ev('session.quiesced', {}));
    expect(
      await screen.findByText('Stopped: the agent and every process it started have ended.'),
    ).toBeInTheDocument();
    // The hold lifts from here.
    await userEvent.click(screen.getByRole('button', { name: 'Lift the hold' }));
    await vi.waitFor(() => expect(screen.queryByRole('region', { name: 'Stop' })).toBeNull());
    expect(outbox.of('lift')).toEqual([{ kind: 'lift', id: '1' }]);
  });

  it("shows the kernel's refusal of a message in words, and gives it back to the composer", async () => {
    const s = script();
    await open('/chats/1', [s.ev('session.opening', opening()), s.ev('session.open', { instance: 1 })]);
    const field = await screen.findByLabelText('Message Mitzo');
    await userEvent.type(field, 'Hello');
    await userEvent.click(screen.getByRole('button', { name: 'Send message' }));
    await vi.waitFor(() => expect(posts()).toHaveLength(1));
    const id = posts()[0].id;
    // The kernel refuses the message: the gateway records the refusal.
    await outboxEvents(outbox.set(id, { state: 'refused', code: 'budget' }));
    expect(await screen.findByText('Not sent: The budget does not allow this.')).toBeInTheDocument();
    expect(screen.getByLabelText('Your message, not sent yet')).toHaveTextContent('Hello');
    // It was never sent, so the owner can take it back.
    await userEvent.click(screen.getByRole('button', { name: 'Take back' }));
    await vi.waitFor(() => expect(outbox.of('take_back')).toHaveLength(1));
    expect(field).toHaveValue('Hello');
    expect(screen.queryByLabelText('Your message, not sent yet')).toBeNull();
  });

  it('a message whose post lost its answer is posted again unchanged when the connection returns', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    outbox.intercept = (kind) =>
      kind === 'post' ? { status: 502, body: { gateway: { code: 'outcome_unknown' } } } : undefined;
    const s = script();
    await open('/chats/1', [s.ev('session.opening', opening()), s.ev('session.open', { instance: 1 })]);
    await userEvent.type(await screen.findByLabelText('Message Mitzo'), 'Hello');
    await userEvent.click(screen.getByRole('button', { name: 'Send message' }));
    expect(await screen.findByLabelText('Your message, not sent yet')).toHaveTextContent('Hello');
    expect(screen.getByText(/Not sent yet: The connection dropped before the answer/)).toBeInTheDocument();
    expect(posts()).toHaveLength(1);
    // The connection returns: the same ID is posted again, and nothing more.
    outbox.intercept = () => undefined;
    await reconnectList();
    await vi.waitFor(() => expect(posts()).toHaveLength(2));
    expect(posts()[1].id).toBe(posts()[0].id);
    expect(await screen.findByText('Waiting to be sent.')).toBeInTheDocument();
    expect(posts()).toHaveLength(2);
  });

  it('shows an event it does not know as unknown, and a state change in words', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const s = script();
    await open('/chats/1', [
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('session.from_the_future', {}),
      s.ev('session.stopping', { cause: 'restart' }),
      s.ev('session.unavailable', { reason: 'not_quiesced', marker_dir: 'm' }),
    ]);
    expect(
      await screen.findByText('An event this version of Mitzo does not know (session.from_the_future).'),
    ).toBeInTheDocument();
    expect(screen.getByText('Stopping: the agent is being restarted.')).toBeInTheDocument();
    expect(
      screen.getByText('Could not be shown stopped: its processes could not be shown stopped.'),
    ).toBeInTheDocument();
  });

  it("the composer says when the chat's own stream is reconnecting, not the list's", async () => {
    const s = script();
    await open('/chats/1', [s.ev('session.opening', opening()), s.ev('session.open', { instance: 1 })]);
    const status = await screen.findByRole('region', { name: 'Conversation status' });
    expect(status).toHaveTextContent('Ready');
    const chatStream = FakeSource.opened.find((o) => o.url.includes('&session=1'))!;
    await act(async () => {
      chatStream.closeFromServer();
      await new Promise((r) => setTimeout(r, 20));
    });
    expect(status).toHaveTextContent('Reconnecting: opening the event stream again in 1 s.');
  });

  it('a closed chat takes no message', async () => {
    const s = script();
    await open('/chats/1', [s.ev('session.opening', opening()), s.ev('session.closed', {})]);
    expect(await screen.findByLabelText('Message Mitzo')).toBeDisabled();
  });
});

/** The chat's settings, while they are open. */
const settings = () => screen.queryByRole('region', { name: 'Chat settings' });
const openSettings = async () => {
  await userEvent.click(await screen.findByRole('button', { name: 'Chat settings' }));
  expect(settings()).not.toBeNull();
};

describe("the chat's mode, in its header", () => {
  const openIdle = async () => {
    const s = script();
    await open('/chats/1', [s.ev('session.opening', opening()), s.ev('session.open', { instance: 1 })]);
    return s;
  };
  const modes = () =>
    within(screen.getByRole('group', { name: 'Mode' })).getAllByRole('button') as HTMLButtonElement[];
  /** The mode the settings show as the chat's. */
  const modeShown = () =>
    modes()
      .filter((b) => b.getAttribute('aria-pressed') === 'true')
      .map((b) => b.textContent);
  const choose = (name: string) =>
    userEvent.click(within(screen.getByRole('group', { name: 'Mode' })).getByRole('button', { name }));

  it('offers Ask, Agent and Auto, sends one mode change, and follows the kernel, not the tap', async () => {
    const s = await openIdle();
    expect(screen.getByText('Idle · Agent')).toBeInTheDocument();
    await openSettings();
    expect(modes().map((b) => b.textContent)).toEqual(['Ask', 'Agent', 'Auto']);
    expect(modeShown()).toEqual(['Agent']);
    await choose('Auto');
    await vi.waitFor(() => expect(commands).toHaveLength(1));
    expect(commands[0].command).toEqual({
      method: 'session.set_mode',
      session: '1',
      expect_policy: 1,
      mode: 'auto',
    });
    // Admitted is not changed: the header and the settings still show the kernel's mode.
    expect(modeShown()).toEqual(['Agent']);
    expect(screen.getByText('Idle · Agent')).toBeInTheDocument();
    await stream(s.ev('session.mode_changed', { mode: 'auto', policy_revision: 2 }));
    expect(modeShown()).toEqual(['Auto']);
    expect(screen.getByText('Idle · Auto')).toBeInTheDocument();
    // Choosing the mode already in force sends nothing.
    await choose('Auto');
    expect(commands).toHaveLength(1);
  });

  it("shows a refusal in words, with no retry, and leaves the kernel's mode", async () => {
    answer = () => json(409, { refused: { code: 'stale' } });
    await openIdle();
    await openSettings();
    await choose('Ask');
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('The session changed since this screen was drawn.');
    expect(within(alert).queryByRole('button', { name: 'Send again' })).toBeNull();
    expect(modeShown()).toEqual(['Agent']);
    await userEvent.click(within(alert).getByRole('button', { name: 'OK' }));
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('an uncertain mode change is sent again unchanged, under the same command ID', async () => {
    answer = () => json(502, { gateway: { code: 'outcome_unknown' } });
    await openIdle();
    await openSettings();
    await choose('Ask');
    const alert = await screen.findByRole('alert');
    answer = admitted;
    await userEvent.click(within(alert).getByRole('button', { name: 'Send again' }));
    await vi.waitFor(() => expect(commands).toHaveLength(2));
    expect(commands[1]).toEqual(commands[0]);
    await vi.waitFor(() => expect(screen.queryByRole('alert')).toBeNull());
  });

  it("with a card offering Auto, each control's outcome shows beside it and only there", async () => {
    answer = () => json(409, { refused: { code: 'stale' } });
    await open('/chats/1', waitingSession(script()));
    const card = screen.getByRole('region', { name: 'Approval required' });
    expect(within(card).getByRole('button', { name: 'Switch this chat to Auto' })).toBeInTheDocument();

    // The header's change: one alert, in its settings, none on the card.
    await openSettings();
    await choose('Ask');
    await vi.waitFor(() => expect(screen.getAllByRole('alert')).toHaveLength(1));
    expect(within(card).queryByRole('alert')).toBeNull();
    let header = screen.getByRole('alert');
    expect(settings()).toContainElement(header);
    // Settings closed, it stays: still one alert, now under the header.
    await userEvent.click(screen.getByRole('button', { name: 'Close chat settings' }));
    expect(settings()).toBeNull();
    expect(screen.getAllByRole('alert')).toHaveLength(1);
    header = screen.getByRole('alert');
    expect(screen.getByRole('banner')).toContainElement(header);
    await userEvent.click(within(header).getByRole('button', { name: 'OK' }));
    expect(screen.queryByRole('alert')).toBeNull();

    // The card's change: one alert, on the card, none under the header.
    await userEvent.click(within(card).getByRole('button', { name: 'Switch this chat to Auto' }));
    await vi.waitFor(() => expect(screen.getAllByRole('alert')).toHaveLength(1));
    expect(within(card).getByRole('alert')).toHaveTextContent(
      'The session changed since this screen was drawn.',
    );
    expect(commands.map((c) => c.command.mode)).toEqual(['ask', 'auto']);
  });

  it('a closed chat shows its mode and offers no change of it', async () => {
    const s = script();
    await open('/chats/1', [s.ev('session.opening', opening('ask')), s.ev('session.closed', {})]);
    expect(await screen.findByText('Closed · Ask')).toBeInTheDocument();
    if (!settings()) await openSettings();
    expect(within(settings()!).queryByRole('group', { name: 'Mode' })).toBeNull();
    expect(within(settings()!).queryByRole('button', { name: 'Close chat' })).toBeNull();
  });

  it('settings close on Escape, giving focus back, and on a tap outside them', async () => {
    await openIdle();
    await openSettings();
    await userEvent.keyboard('{Escape}');
    expect(settings()).toBeNull();
    expect(screen.getByRole('button', { name: 'Chat settings' })).toHaveFocus();
    await openSettings();
    await userEvent.click(screen.getByRole('log', { name: 'Conversation' }));
    expect(settings()).toBeNull();
    expect(commands).toHaveLength(0);
  });
});

describe('closing a chat from its screen', () => {
  const openRunning = async () => {
    const s = script();
    await open('/chats/1', [
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'List the files')),
    ]);
    return s;
  };
  const confirm = () => screen.queryByRole('region', { name: 'Close the chat' });
  const askToClose = async () => {
    await openSettings();
    await userEvent.click(screen.getByRole('button', { name: 'Close chat' }));
  };

  it('asks first, then sends one close at the revision, and shows Closed from the kernel', async () => {
    const s = await openRunning();
    await askToClose();
    // One tap only asks: nothing is sent.
    expect(commands).toHaveLength(0);
    expect(confirm()).toHaveTextContent('A running turn is cancelled');
    await userEvent.click(
      within(confirm() as HTMLElement).getByRole('button', { name: 'Close the chat' }),
    );
    await vi.waitFor(() => expect(commands).toHaveLength(1));
    expect(commands[0].command).toEqual({ method: 'session.close', session: '1', expect: 3 });
    expect(confirm()).toBeNull();
    // Admitted is not closed: the chat says so only on the kernel's events.
    expect(screen.getByLabelText('Message Mitzo')).not.toBeDisabled();
    await stream(
      s.ev('session.stopping', { cause: 'close' }),
      s.ev('session.quiesced', {}),
      s.ev('session.closed', {}),
    );
    const heading = screen.getByText('Closed · Agent', { selector: '.workspace-controls-context > span' });
    expect(heading).toBeInTheDocument();
    expect(screen.getByLabelText('Message Mitzo')).toBeDisabled();
    if (!settings()) await openSettings();
    expect(within(settings()!).queryByRole('group', { name: 'Mode' })).toBeNull();
    expect(within(settings()!).queryByRole('button', { name: 'Close chat' })).toBeNull();
  });

  it('"Keep it" sends nothing', async () => {
    await openRunning();
    await askToClose();
    await userEvent.click(within(confirm() as HTMLElement).getByRole('button', { name: 'Keep it' }));
    expect(confirm()).toBeNull();
    expect(commands).toHaveLength(0);
  });

  it('shows a refusal in words', async () => {
    answer = () => json(409, { refused: { code: 'stale' } });
    await openRunning();
    await askToClose();
    await userEvent.click(
      within(confirm() as HTMLElement).getByRole('button', { name: 'Close the chat' }),
    );
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'The session changed since this screen was drawn.',
    );
  });

  it('an uncertain close is sent again unchanged, under the same command ID', async () => {
    answer = () => json(502, { gateway: { code: 'outcome_unknown' } });
    await openRunning();
    await askToClose();
    await userEvent.click(
      within(confirm() as HTMLElement).getByRole('button', { name: 'Close the chat' }),
    );
    const alert = await screen.findByRole('alert');
    answer = admitted;
    await userEvent.click(within(alert).getByRole('button', { name: 'Send again' }));
    await vi.waitFor(() => expect(commands).toHaveLength(2));
    expect(commands[1]).toEqual(commands[0]);
  });

  it('a close the kernel had nothing to do for says so', async () => {
    answer = () => json(200, { result: { answer: 'no_effect' } });
    await openRunning();
    await askToClose();
    await userEvent.click(
      within(confirm() as HTMLElement).getByRole('button', { name: 'Close the chat' }),
    );
    expect(
      await screen.findByText('Nothing changed: the chat was already closed or closing.', {
        exact: false,
      }),
    ).toBeInTheDocument();
  });

  it('an open question to close does not follow the owner to another chat', async () => {
    views = [wireView('1'), wireView('2', { name: 'Other chat', name_source: 'first_input' })];
    await openRunning();
    await askToClose();
    expect(confirm()).not.toBeNull();
    // Straight to another chat, as a notification's tap does: the same page stays.
    await act(async () => {
      window.history.pushState({}, '', '/chats/2');
      window.dispatchEvent(new PopStateEvent('popstate'));
      await new Promise((r) => setTimeout(r, 20));
    });
    expect(await screen.findByText('Other chat')).toBeInTheDocument();
    expect(confirm()).toBeNull();
    expect(commands).toHaveLength(0);
  });

  it('a closed chat offers no close', async () => {
    const s = script();
    await open('/chats/1', [s.ev('session.opening', opening()), s.ev('session.closed', {})]);
    expect(await screen.findByLabelText('Message Mitzo')).toBeDisabled();
    await openSettings();
    expect(within(settings()!).queryByRole('button', { name: 'Close chat' })).toBeNull();
  });
});

describe('what a chat started with, in its settings', () => {
  const chat = (digest?: string, type: 'session.open' | 'session.closed' = 'session.open') => {
    const s = script();
    return open('/chats/1', [s.ev('session.opening', opening('agent', digest)), s.ev(type, { instance: 1 })]);
  };

  it.each(['session.open', 'session.closed'] as const)('is its knowledge’s revision (%s)', async (type) => {
    await chat(EARLIER_DIGEST, type);
    await openSettings();
    expect(await within(settings()!).findByText(new RegExp(`revision ${EARLIER_REVISION}`))).toBeVisible();
  });

  it('is not recorded for an older chat', async () => {
    await chat();
    await openSettings();
    expect(await within(settings()!).findByText(/^Not recorded\./)).toBeVisible();
  });

  it('that cannot be read says why, and is read again when asked', async () => {
    toldFails = true;
    await chat(EARLIER_DIGEST);
    await openSettings();
    expect(await within(settings()!).findByRole('alert')).toHaveTextContent(
      'Couldn’t read what this chat started with. The gateway cannot reach its database.',
    );
    toldFails = false;
    await userEvent.click(within(settings()!).getByRole('button', { name: 'Try again' }));
    expect(await within(settings()!).findByText(new RegExp(EARLIER_REVISION))).toBeVisible();
  });
});

describe('recovery in the chat itself', () => {
  const openIdle = async () => {
    const s = script();
    await open('/chats/1', [s.ev('session.opening', opening()), s.ev('session.open', { instance: 1 })]);
    return s;
  };
  const section = () => screen.findByRole('region', { name: 'Needs you in this chat' });

  it('an unknown outcome is shown with its operation, and Acknowledge sends one acknowledgement', async () => {
    needsItems = [unknownItem('1', 'g1.1')];
    await openIdle();
    const here = await section();
    expect(here).toHaveTextContent('Outcome unknown');
    expect(here).toHaveTextContent(
      'It is not known whether Bash took effect: the agent’s process was lost.',
    );
    // In its own chat: no link back to the chat.
    expect(within(here).queryByRole('link')).toBeNull();
    // Nothing is sent again by itself.
    expect(commands).toHaveLength(0);
    await userEvent.click(within(here).getByRole('button', { name: 'Acknowledge' }));
    await vi.waitFor(() => expect(commands).toHaveLength(1));
    expect(commands[0].command).toEqual({ method: 'op.acknowledge', session: '1', op: 'g1.1' });
  });

  it('a chat that could not be shown stopped offers Retry and Abandon, at the revision', async () => {
    needsItems = [unavailableItem('1', 7)];
    await openIdle();
    const here = await section();
    expect(here).toHaveTextContent(
      'The chat cannot go on: its processes could not be shown stopped.',
    );
    expect(within(here).getByRole('button', { name: 'Abandon' })).toBeInTheDocument();
    await userEvent.click(within(here).getByRole('button', { name: 'Retry' }));
    await vi.waitFor(() => expect(commands).toHaveLength(1));
    expect(commands[0].command).toEqual({
      method: 'session.retry_containment',
      session: '1',
      expect: 7,
    });
  });

  it('a refused recovery command is shown in words in the chat', async () => {
    needsItems = [unavailableItem('1', 7)];
    answer = () => json(409, { refused: { code: 'stale' } });
    await openIdle();
    const here = await section();
    await userEvent.click(within(here).getByRole('button', { name: 'Retry' }));
    expect(await within(here).findByRole('alert')).toHaveTextContent(
      'The session changed since this screen was drawn.',
    );
  });

  it('a recovery hold says what the owner does, with no command', async () => {
    needsItems = [recoveryHoldItem('1')];
    await openIdle();
    const here = await section();
    expect(here).toHaveTextContent('Something may have been left half done.');
    expect(here).toHaveTextContent('Answer the next approval in this chat.');
    expect(within(here).queryByRole('button')).toBeNull();
  });

  it("shows only this chat's items, and leaves a waiting approval to its card", async () => {
    needsItems = [approvalItem('1'), unknownItem('2', 'g2.1')];
    await openIdle();
    // Wait for the list to be read before saying nothing is shown.
    await vi.waitFor(() => expect(useNeedsYou.getState().view?.items).toHaveLength(2));
    expect(screen.queryByRole('region', { name: 'Needs you in this chat' })).toBeNull();
  });

  it('leaves an expired approval to its transcript row, so Ask again is offered once', async () => {
    const expired = {
      ...approvalItem('1'),
      id: 'approval_expired:1:g1.1',
      kind: 'approval_expired',
      group: 'decision' as const,
      reason: 'expired',
      resolve: [
        { by: 'application' as const, action: 'ask_again' },
        { by: 'application' as const, action: 'not_needed' },
      ],
    };
    needsItems = [expired];
    await openIdle();
    await vi.waitFor(() => expect(useNeedsYou.getState().view?.items).toHaveLength(1));
    expect(screen.queryByRole('region', { name: 'Needs you in this chat' })).toBeNull();
  });
});

describe('a long chat', () => {
  /** A chat of `n` turns, each a question, an answer and its end. */
  function longChat(n: number) {
    const s = script();
    const events: Wire[] = [s.ev('session.opening', opening()), s.ev('session.open', { instance: 1 })];
    const starts: { at: string; after: string; turn: string }[] = [];
    for (let i = 1; i <= n; i += 1) {
      const turn = i.toString(16).padStart(32, '0');
      const before = events[events.length - 1].cursor;
      const started = s.ev('turn.started', prompt(turn, `Question ${i}`));
      // As the gateway's index has it: the turn's first event, after the event before it.
      starts.push({ at: started.cursor, after: before, turn });
      events.push(
        started,
        s.ev('turn.content', assistant(turn, `Answer ${i}`)),
        s.ev('turn.ended', { turn, reason: 'completed' }),
      );
    }
    return { events, starts };
  }

  /** The events after `cursor` (all of them after `start`). */
  const eventsAfter = (events: Wire[], cursor: string) =>
    cursor === 'start' ? events : events.slice(events.findIndex((e) => e.cursor === cursor) + 1);

  const chatUrl = (after: string) => `/api/events?after=${after}&session=1`;

  /** The open stream whose URL is `url`. */
  async function streamAt(url: string): Promise<FakeSource> {
    let found: FakeSource | undefined;
    await vi.waitFor(() => {
      found = FakeSource.opened.find((o) => o.url === url && o.readyState !== 2);
      expect(found).toBeDefined();
    });
    return found!;
  }

  async function send(source: FakeSource, events: Wire[]) {
    await act(async () => {
      source.send(...events);
      await new Promise((r) => setTimeout(r, 20));
    });
  }

  /** The questions the transcript shows, in order. */
  const questions = () =>
    within(screen.getByRole('log', { name: 'Conversation' }))
      .queryAllByLabelText('Message from you')
      .map((m) => /Question \d+/.exec(m.textContent ?? '')?.[0]);

  const range = (from: number, to: number) =>
    Array.from({ length: to - from + 1 }, (_, i) => `Question ${from + i}`);

  it('a long chat opens at its end and pages backwards', async () => {
    const { events, starts } = longChat(12);
    turnStarts = { '1': starts };
    views = [wireView('1', { name: 'Question 1', name_source: 'first_input' })];
    window.history.pushState({}, '', '/chats/1');
    render(<App />);

    // It opens at its end: the last page of turns, read after its first turn's start.
    const last = starts[12 - PAGE_TURNS];
    const chat = await streamAt(chatUrl(last.after));
    expect(FakeSource.opened.some((o) => o.url === chatUrl('start'))).toBe(false);
    await send(chat, eventsAfter(events, last.after));
    expect(questions()).toEqual(range(13 - PAGE_TURNS, 12));
    expect(screen.queryByText(`Answer ${12 - PAGE_TURNS}`)).toBeNull();
    // Its state is the session's, from the read and the events after it.
    expect(screen.getByRole('region', { name: 'Conversation status' })).toHaveTextContent('Ready');

    // Earlier: the page before, whole turns, read on a stream of its own up to the page shown.
    await userEvent.click(screen.getByRole('button', { name: 'Show earlier messages' }));
    const middle = starts[12 - 2 * PAGE_TURNS];
    const page = await streamAt(chatUrl(middle.after));
    expect(screen.getByText('Loading earlier messages…')).toBeInTheDocument();
    // The gateway sends everything after the cursor; the page stops at the first event shown.
    await send(page, eventsAfter(events, middle.after));
    expect(page.readyState).toBe(2);
    expect(questions()).toEqual(range(13 - 2 * PAGE_TURNS, 12));

    // Earlier again: the rest, from the start of the log.
    await userEvent.click(screen.getByRole('button', { name: 'Show earlier messages' }));
    const first = await streamAt(chatUrl('start'));
    await send(first, events);
    expect(first.readyState).toBe(2);
    // No gap and no duplicate.
    expect(questions()).toEqual(range(1, 12));
    expect(screen.queryByRole('button', { name: 'Show earlier messages' })).toBeNull();
    const paged = screen.getByRole('log', { name: 'Conversation' }).innerHTML;

    // The same chat folded from the start renders the same.
    cleanup();
    useChat.setState({ ...EMPTY_CHATS, ...CHAT_RESET });
    FakeSource.opened = [];
    turnStarts = {};
    window.history.pushState({}, '', '/');
    await open('/chats/1', events);
    expect(questions()).toEqual(range(1, 12));
    expect(screen.getByRole('log', { name: 'Conversation' }).innerHTML).toBe(paged);
  });

  it('scrolling up near the top reads one page; opening, folding and arriving read none', async () => {
    const { events, starts } = longChat(12);
    turnStarts = { '1': starts };
    views = [wireView('1', { name: 'Question 1', name_source: 'first_input' })];
    // The log's height, as a browser would lay it out: each row 100 px.
    let row = 100;
    vi.spyOn(HTMLElement.prototype, 'scrollHeight', 'get').mockImplementation(function (
      this: HTMLElement,
    ) {
      return this.className === 'chat-messages' ? this.children.length * row : 0;
    });
    vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(300);
    window.history.pushState({}, '', '/chats/1');
    render(<App />);
    const last = starts[12 - PAGE_TURNS];
    await send(await streamAt(chatUrl(last.after)), eventsAfter(events, last.after));
    const log = screen.getByRole('log', { name: 'Conversation' });
    const scrollTo = async (top: number) => {
      log.scrollTop = top;
      fireEvent.scroll(log);
      await act(async () => {
        await new Promise((r) => setTimeout(r, 20));
      });
    };
    const pages = () => FakeSource.opened.filter((o) => o.url.includes('session=1')).length;
    // Opened at its end: only its own stream.
    expect(pages()).toBe(1);
    // A reply that folds makes the log shorter: still at the end, nobody scrolled.
    row = 60;
    await scrollTo(log.scrollHeight - 300);
    expect(pages()).toBe(1);

    row = 100;
    await scrollTo(200);
    expect(pages()).toBe(2);
    const middle = starts[12 - 2 * PAGE_TURNS];
    await send(await streamAt(chatUrl(middle.after)), eventsAfter(events, middle.after));
    expect(questions()).toEqual(range(13 - 2 * PAGE_TURNS, 12));
    // The page arrived above and the place was kept: that scroll is not the reader's.
    fireEvent.scroll(log);
    expect(pages()).toBe(2);
    // Down is not towards it.
    await scrollTo(log.scrollTop + 10);
    expect(pages()).toBe(2);
    await scrollTo(100);
    expect(pages()).toBe(3);
  });

  it('a page that can no longer be read says so, and one that failed can be tried again', async () => {
    const { events, starts } = longChat(12);
    turnStarts = { '1': starts };
    views = [wireView('1', { name: 'Question 1', name_source: 'first_input' })];
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    window.history.pushState({}, '', '/chats/1');
    render(<App />);
    const last = starts[12 - PAGE_TURNS];
    await send(await streamAt(chatUrl(last.after)), eventsAfter(events, last.after));
    const pageUrl = chatUrl(starts[12 - 2 * PAGE_TURNS].after);

    // The stream closed before the page was read: shown with its reason, and tried again.
    await userEvent.click(screen.getByRole('button', { name: 'Show earlier messages' }));
    const lost = await streamAt(pageUrl);
    await act(async () => {
      lost.closeFromServer();
      await new Promise((r) => setTimeout(r, 20));
    });
    expect(screen.getByText(/Earlier messages could not be read:/)).toBeInTheDocument();
    expect(console.warn).toHaveBeenCalledWith(
      '[mitzo] earlier page read failed',
      expect.objectContaining({ stage: 'transcript_page', session: '1' }),
    );
    await userEvent.click(screen.getByRole('button', { name: 'Retry earlier messages' }));

    // The kernel no longer keeps that page: said so, and the page shown stays.
    const rotated = await streamAt(pageUrl);
    await act(async () => {
      rotated.emit('refused', JSON.stringify({ code: 'history_rotated' }));
      await new Promise((r) => setTimeout(r, 20));
    });
    expect(screen.getByText('Earlier messages are no longer kept.')).toBeInTheDocument();
    expect(questions()).toEqual(range(13 - PAGE_TURNS, 12));
  });

  it('a chat whose last page the log no longer keeps is read from the oldest event still kept', async () => {
    const { events, starts } = longChat(12);
    turnStarts = { '1': starts };
    views = [wireView('1', { name: 'Question 1', name_source: 'first_input', mode: 'auto' })];
    listCursor = events[events.length - 1].cursor;
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    window.history.pushState({}, '', '/chats/1');
    render(<App />);
    // The gateway's turn starts outlive a rotation: the last page's start is gone.
    const last = starts[12 - PAGE_TURNS];
    const page = await streamAt(chatUrl(last.after));
    await act(async () => {
      page.emit('refused', JSON.stringify({ code: 'history_rotated' }));
      await new Promise((r) => setTimeout(r, 20));
    });
    // Read from the start instead: the log now begins at turn 10, without the opening.
    const whole = await streamAt(chatUrl('start'));
    const kept = eventsAfter(events, starts[9].after);
    await send(whole, kept);
    expect(questions()).toEqual(range(10, 12));
    expect(screen.queryByRole('button', { name: 'Show earlier messages' })).toBeNull();
    expect(screen.queryByText('Earlier messages are no longer kept.')).toBeNull();
    // Its view is the session's read, not one made up for a missing opening.
    await vi.waitFor(() => expect(useChat.getState().transcripts['1'].chats.sessions['1'].view.mode).toBe('auto'));
    expect(screen.getByRole('region', { name: 'Conversation status' })).toHaveTextContent('Ready');
    expect(console.warn).toHaveBeenCalledWith(
      '[mitzo] transcript page rotated out; read from the start',
      expect.objectContaining({ stage: 'transcript_page', code: 'history_rotated', session: '1' }),
    );
  });

  it('paging back to a log that rotated past the opening keeps the session read', async () => {
    const { events, starts } = longChat(8);
    turnStarts = { '1': starts };
    // A mode the fold could only guess without the opening.
    views = [wireView('1', { name: 'Question 1', name_source: 'first_input', mode: 'auto' })];
    // A read is as of the log's end, after every event the chat shows.
    listCursor = events[events.length - 1].cursor;
    window.history.pushState({}, '', '/chats/1');
    render(<App />);
    const last = starts[8 - PAGE_TURNS];
    await send(await streamAt(chatUrl(last.after)), eventsAfter(events, last.after));
    expect(questions()).toEqual(range(9 - PAGE_TURNS, 8));
    // Earlier reads from the start, where the log now begins at turn 2.
    await userEvent.click(screen.getByRole('button', { name: 'Show earlier messages' }));
    const first = await streamAt(chatUrl('start'));
    await send(first, eventsAfter(events, starts[1].after));
    expect(questions()).toEqual(range(2, 8));
    // The view is the session's read again, not one guessed for the missing opening.
    await vi.waitFor(() => expect(useChat.getState().transcripts['1'].chats.sessions['1'].view.mode).toBe('auto'));
    expect(screen.getByRole('region', { name: 'Conversation status' })).toHaveTextContent('Ready');
  });

  it('a chat whose turn starts cannot be read is read from the start, as before', async () => {
    const { events } = longChat(8);
    views = [wireView('1', { name: 'Question 1', name_source: 'first_input' })];
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const fetchMock = vi.mocked(fetch);
    const answerOf = fetchMock.getMockImplementation()!;
    fetchMock.mockImplementation(async (url, init) =>
      String(url).endsWith('/turns')
        ? json(503, { gateway: { code: 'store_unavailable' } })
        : answerOf(url, init),
    );
    await open('/chats/1', events);
    expect(questions()).toEqual(range(1, 8));
    expect(screen.queryByRole('button', { name: 'Show earlier messages' })).toBeNull();
    expect(console.warn).toHaveBeenCalledWith(
      '[mitzo] transcript read from the start',
      expect.objectContaining({ stage: 'transcript_turns', code: 'store_unavailable' }),
    );
  });
});
