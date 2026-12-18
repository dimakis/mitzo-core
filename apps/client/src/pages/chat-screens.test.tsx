// The chat screens end to end through the client: the real app, store and
// gateway client, with only the gateway's HTTP answers (`fetch`) and its event
// stream (`EventSource`) played by the test, as the gateway would send them.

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
  script,
  STEER_1,
  TURN_1,
  waitingSession,
  wireView,
  type Wire,
} from '../data/chat/test-fixtures';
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

/** The gateway's outbox and holds. */
let outbox: FakeOutbox;

beforeEach(() => {
  commands = [];
  answer = admitted;
  views = [wireView('1', { name: 'List the files', name_source: 'first_input' })];
  listCursor = 'start';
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
      if (url === '/api/command') {
        const e = JSON.parse(String(init?.body)) as Envelope;
        commands.push(e);
        return answer(e);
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
      if (url.startsWith('/api/needs-you')) {
        return json(200, { needs_you: { sources: [], items: [] } });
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
    await new Promise((r) => setTimeout(r, 20));
  });
}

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
    await open('/');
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
    await open('/');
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

  it('sends a turn, keeps the text until it is admitted, then steers the running turn', async () => {
    const s = script();
    await open('/chats/1', [s.ev('session.opening', opening()), s.ev('session.open', { instance: 1 })]);
    const field = await screen.findByLabelText('Message Mitzo');
    await userEvent.type(field, 'Hello');
    await userEvent.click(screen.getByRole('button', { name: 'Send message' }));
    expect(commands[0].command).toEqual({
      method: 'turn.submit',
      session: '1',
      expect: 2,
      prompt: 'Hello',
    });
    expect(field).toHaveValue('');

    await stream(s.ev('turn.started', prompt(TURN_1, 'Hello')));
    expect(screen.getByLabelText('Message from you')).toHaveTextContent('Hello');

    await userEvent.type(field, 'Also this');
    await userEvent.click(screen.getByRole('button', { name: 'Steer current turn' }));
    expect(commands[1].command).toEqual({
      method: 'turn.steer',
      session: '1',
      turn: TURN_1,
      instance: 1,
      text: 'Also this',
    });
    await stream(
      s.ev('turn.steer', {
        steer: STEER_1,
        turn: TURN_1,
        origin: 'owner',
        content_digest: 'x',
        content: { text: 'Also this' },
      }),
      s.ev('steer.written', { steer: STEER_1, turn: TURN_1 }),
    );
    expect(screen.getByText('Steer: Sent. The agent takes it at its next step.')).toBeInTheDocument();
  });

  it('a discarded steer is not sent again without the owner', async () => {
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
    expect(commands[0].command).toMatchObject({ method: 'turn.submit', prompt: 'more' });
    // Sent once: the row no longer offers it.
    expect(screen.getByText(/Sent again as a new message\./)).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Send again' })).toBeNull();
    expect(commands).toHaveLength(1);
  });

  it('a steer resent with a lost answer offers one "Send again", with the same ID, then none', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    answer = () => json(502, { gateway: { code: 'outcome_unknown' } });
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
    await userEvent.click(await screen.findByRole('button', { name: 'Send again' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('it may or may not have happened');
    expect(screen.getAllByRole('button', { name: 'Send again' })).toHaveLength(1);
    answer = admitted;
    await userEvent.click(screen.getByRole('button', { name: 'Send again' }));
    expect(commands).toHaveLength(2);
    expect(commands[1].id).toBe(commands[0].id);
    expect(screen.getByText(/Sent again as a new message\./)).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Send again' })).toBeNull();
  });

  it('stops the running turn, and says when it has stopped', async () => {
    const s = script();
    await open('/chats/1', [
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'go')),
    ]);
    await userEvent.click(await screen.findByRole('button', { name: 'Stop generation' }));
    expect(commands[0].command).toEqual({ method: 'turn.cancel', session: '1', turn: TURN_1 });
    await stream(
      s.ev('turn.cancelling', { turn: TURN_1, cause: 'owner', deadline: 1 }),
      s.ev('turn.ended', { turn: TURN_1, reason: 'cancelled' }),
    );
    expect(screen.getByText('Stopped.')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Stop generation' })).toBeNull();
  });

  it("shows the kernel's refusal in words and keeps the message", async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    answer = () => json(409, { refused: { code: 'budget' } });
    const s = script();
    await open('/chats/1', [s.ev('session.opening', opening()), s.ev('session.open', { instance: 1 })]);
    const field = await screen.findByLabelText('Message Mitzo');
    await userEvent.type(field, 'Hello');
    await userEvent.click(screen.getByRole('button', { name: 'Send message' }));
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'The budget does not allow this. Raise the budget, or wait for tomorrow.',
    );
    expect(field).toHaveValue('Hello');
  });

  it('a lost answer offers "Send again", which sends the same command ID', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    answer = () => json(502, { gateway: { code: 'outcome_unknown' } });
    const s = script();
    await open('/chats/1', [s.ev('session.opening', opening()), s.ev('session.open', { instance: 1 })]);
    await userEvent.type(await screen.findByLabelText('Message Mitzo'), 'Hello');
    await userEvent.click(screen.getByRole('button', { name: 'Send message' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('it may or may not have happened');
    answer = admitted;
    await userEvent.click(screen.getByRole('button', { name: 'Send again' }));
    expect(commands).toHaveLength(2);
    expect(commands[1].id).toBe(commands[0].id);
    expect(screen.queryByRole('alert')).toBeNull();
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
    expect(status).toHaveTextContent('Idle');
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
