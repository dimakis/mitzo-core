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
  FakeSource,
  opening,
  prompt,
  script,
  STEER_1,
  TURN_1,
  waitingSession,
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

beforeEach(() => {
  commands = [];
  answer = admitted;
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
      if (url.startsWith('/api/needs-you')) {
        return json(200, { needs_you: { sources: [], items: [] } });
      }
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
  useChat.setState({ ...EMPTY_CHATS, stream: { state: 'idle' }, actions: {}, resentSteers: {} });
  useSession.setState({ auth: { state: 'checking' }, kernel: null });
  window.history.pushState({}, '', '/');
});

/** Opens the app at `path` and sends `events` on its stream. */
async function open(path: string, events: Wire[]) {
  window.history.pushState({}, '', path);
  render(<App />);
  // Signed in once the gateway's /api/me answers; then the stream opens.
  await vi.waitFor(() => expect(FakeSource.opened).toHaveLength(1));
  expect(FakeSource.latest().url).toBe('/api/events?after=start');
  await stream(...events);
}

/** Sends events on the open stream and lets the store fold them. */
async function stream(...events: Wire[]) {
  await act(async () => {
    FakeSource.latest().send(...events);
    await new Promise((r) => setTimeout(r, 20));
  });
}

describe('the chat list', () => {
  it('lists chats by state, those that need the owner first, and opens one', async () => {
    const s = script();
    await open('/', [
      s.ev('session.opening', opening(), '2'),
      s.ev('turn.started', prompt(TURN_1, 'Idle chat'), '2'),
      s.ev('turn.ended', { turn: TURN_1, reason: 'completed' }, '2'),
      ...waitingSession(s),
      s.ev('session.opening', opening(), '3'),
      s.ev('session.closed', {}, '3'),
    ]);
    const needs = await screen.findByRole('region', { name: 'Needs you' });
    expect(within(needs).getByRole('link', { name: 'Open List the files' })).toHaveTextContent(
      'Waiting for you',
    );
    const chats = screen.getByRole('region', { name: 'Chats' });
    expect(within(chats).getByRole('link', { name: 'Open Idle chat' })).toHaveTextContent('Idle');
    // Closed chats sit behind "Show closed"; no row is untitled.
    expect(screen.queryByRole('link', { name: 'Open Chat 3' })).toBeNull();
    await userEvent.click(screen.getByRole('button', { name: 'Show closed (1)' }));
    expect(screen.getByRole('link', { name: 'Open Chat 3' })).toHaveTextContent('Closed');

    await userEvent.click(screen.getByRole('link', { name: 'Open List the files' }));
    expect(await screen.findByRole('log', { name: 'Conversation' })).toBeInTheDocument();
    // The stream is not opened again for the chat.
    expect(FakeSource.opened).toHaveLength(1);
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

  it('a closed chat takes no message', async () => {
    const s = script();
    await open('/chats/1', [s.ev('session.opening', opening()), s.ev('session.closed', {})]);
    expect(await screen.findByLabelText('Message Mitzo')).toBeDisabled();
  });
});
