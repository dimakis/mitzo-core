// A new chat end to end through the client (slice 13): the real app,
// stores and gateway client, with only the gateway's HTTP answers and its
// event stream played by the test.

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
  opening,
  prompt,
  script,
  TURN_1,
  type Wire,
} from '../data/chat/test-fixtures';
import { forgetPicks } from '../components/chat/newChatChoices';
import { MISSING_CAPABILITY } from '../data/open/picker';
import { useOpen } from '../data/open/store';
import {
  ACCOUNTS,
  CLAUDE,
  CODEX,
  json,
  NOTHING_DIGEST,
  opened,
  REVISION,
  told,
  type Ask,
} from '../data/open/test-fixtures';
import { describeRefusal } from '../data/refusals';
import { useSession } from '../data/store';

interface Call {
  url: string;
  body?: Record<string, unknown>;
}

const without = (why: string) => json(409, { gateway: { code: 'knowledge_unavailable', why } });

let calls: Call[];
let manifests: unknown[];
/** The kernel's count for the day, and its cap. */
let day: Record<string, number>;
let commandAnswer: () => Response | Promise<Response>;
let repositoriesAnswer: () => Response;
/** Why the gateway has no knowledge to give, if it has none. */
let noKnowledge: string | null;
/** What the gateway says a chat is told. */
let toldAnswer: (ask: Ask) => unknown;

/** The gateway's outbox and holds. */
let outbox: FakeOutbox;

beforeEach(() => {
  calls = [];
  day = { day_count: 12 };
  manifests = [CLAUDE, CODEX];
  noKnowledge = null;
  toldAnswer = (ask) => told(ask);
  commandAnswer = () => opened('7');
  repositoriesAnswer = () => json(200, { repositories: [{ name: 'project' }] });
  outbox = new FakeOutbox();
  vi.stubGlobal('EventSource', FakeSource);
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      const body = init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : undefined;
      calls.push({ url, body });
      switch (url) {
        case '/api/me':
          return json(200, {
            device: 'iPhone',
            expires_at: 1_900_000_000_000,
            kernel: { state: 'connected', owner: 'o1', generation: 3 },
          });
        case '/api/manifests':
          return json(200, { result: { cursor: 'start', manifests } });
        case '/api/accounts':
          return json(200, { result: { cursor: 'start', accounts: ACCOUNTS } });
        case '/api/knowledge':
          return noKnowledge ? without(noKnowledge) : json(200, { revision: REVISION });
        case '/api/instructions': {
          const ask = body as unknown as Ask;
          if (ask.knowledge === 'latest' && noKnowledge) return without(noKnowledge);
          return json(200, await toldAnswer(ask));
        }
        case '/api/repositories':
          return repositoriesAnswer();
        case '/api/working-copies':
          return json(200, { repository: 'project', path: `/copies/project--${String(body?.request)}` });
        case '/api/command':
          return commandAnswer();
        case '/api/installation':
          return json(200, { result: { cursor: 'start', installation: day } });
        case '/api/sessions?live_only=true':
          return json(200, { result: { cursor: 'start', sessions: [] } });
        case '/api/sessions':
          // The chat list's read: no sessions yet, followed from the start.
          return json(200, { result: { cursor: 'start', sessions: [] } });
        default:
          // Every signed-in screen reads the Needs-you list (with `?after=`).
          if (url.startsWith('/api/needs-you')) {
            return json(200, { needs_you: { sources: [], items: [] } });
          }
          const routed = outbox.route(url, init);
          if (routed) return json(routed.status, routed.body);
          return json(404, {});
      }
    }),
  );
});

beforeAll(async () => {
  await Promise.all([import('./Chat'), import('./Chats')]);
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  FakeSource.opened = [];
  localStorage.clear();
  useChat.setState({
    ...EMPTY_CHATS,
    ...CHAT_RESET,
  });
  forgetPicks();
  useOpen.setState({
    manifests: { state: 'idle' },
    accounts: { state: 'idle' },
    repositories: { state: 'idle' },
    knowledge: { state: 'idle' },
    toldOf: {},
    harnessOf: {},
    attempt: null,
  });
  useSession.setState({ auth: { state: 'checking' }, kernel: null });
  window.history.pushState({}, '', '/');
});

const field = () => screen.getByRole('textbox', { name: 'Message Mitzo' });
const sendButton = () => screen.getByRole('button', { name: 'Start session' });
const rail = () => screen.getByRole('region', { name: 'Conversation status' });
const commands = () => calls.filter((c) => c.url === '/api/command').map((c) => c.body);
/** The messages posted to the gateway's outbox. */
const posted = () => calls.filter((c) => c.url === '/api/messages' && c.body).map((c) => c.body);

/** A new chat, its choices read. */
async function newChat() {
  window.history.pushState({}, '', '/new');
  render(<App />);
  await screen.findByRole('heading', { name: 'New chat' });
  await vi.waitFor(() => expect(rail()).not.toHaveTextContent('Loading'));
}

async function write(text: string) {
  await userEvent.type(field(), text);
  await userEvent.click(sendButton());
}

/** The settings, open on their rows or on one row's page. */
async function settings(row?: string) {
  await userEvent.click(screen.getByRole('button', { name: 'Chat settings' }));
  const panel = screen.getByRole('region', { name: 'Chat settings' });
  if (row) await userEvent.click(within(panel).getByRole('button', { name: new RegExp(`^${row},`) }));
  return within(panel);
}

const back = () => userEvent.click(screen.getByRole('button', { name: 'Back to chat settings' }));

/** Sends events on the open chat's own stream when there is one, else on the list's. */
async function stream(...events: Wire[]) {
  const open = [...FakeSource.opened].reverse().filter((s) => s.readyState !== 2);
  const target = open.find((s) => s.url.includes('&session=')) ?? open[0];
  if (!target) throw new Error('no open stream');
  await act(async () => {
    target.send(...events);
    await new Promise((r) => setTimeout(r, 20));
  });
}

describe('a new chat', () => {
  it('is the chat screen, empty and ready to type, with nothing about limits or internals', async () => {
    await newChat();
    expect(screen.getByRole('button', { name: 'Replay Mitzo waterfall' })).toBeVisible();
    expect(field()).toBeEnabled();
    expect(rail()).toHaveTextContent('Ready');
    expect(sendButton()).toBeDisabled();
    expect(screen.queryByRole('form')).toBeNull();
    expect(screen.queryByRole('note')).toBeNull();
    const page = document.querySelector('.chat-page')?.textContent ?? '';
    expect(page).toContain('work-key · model-large · Agent');
    expect(page).not.toMatch(/harness|kernel|publication|instructions|sha256|cannot|claude-code/i);
  });

  it('the first Send opens the session with the defaults, then sends the message to it', async () => {
    await newChat();
    await write('Hello there');
    await vi.waitFor(() => expect(window.location.pathname).toBe('/chats/7'));
    expect(commands()).toEqual([
      expect.objectContaining({
        owner: 'o1',
        generation: 3,
        command: {
          method: 'session.open',
          config: expect.objectContaining({
            harness: 'claude-code',
            account: 'work-key',
            model: 'model-large',
            mode: 'agent',
            budget: 1000,
          }),
        },
      }),
    ]);
    await vi.waitFor(() =>
      expect(posted()).toEqual([{ id: expect.any(String), session: '7', text: 'Hello there' }]),
    );
    // The message is on the screen before the chat's own events are, and the field is free.
    expect(screen.getByText('Hello there')).toBeVisible();
    expect(screen.queryByText(/it does not exist/)).toBeNull();
    expect(field()).toHaveValue('');
  });

  it('keeps the focus in the field as the chat opens, so a phone keeps its keyboard', async () => {
    await newChat();
    const written = field() as HTMLTextAreaElement;
    const lost = vi.fn();
    written.addEventListener('blur', lost);
    await write('Hello');
    await vi.waitFor(() => expect(window.location.pathname).toBe('/chats/7'));
    await screen.findByRole('button', { name: 'Send message' });
    // The same field, never a new one given the focus: iOS opens no keyboard for that.
    expect(field()).toBe(written);
    expect(written).toHaveFocus();
    expect(lost).not.toHaveBeenCalled();
  });

  it('shows the message while the chat opens, and opens one chat however often it is sent', async () => {
    let answer: (r: Response) => void = () => {};
    commandAnswer = () => new Promise((r) => (answer = r));
    await newChat();
    await write('Hello');
    await vi.waitFor(() => expect(commands()).toHaveLength(1));
    expect(screen.getByText('Hello', { selector: '.msg-bubble *' })).toBeVisible();
    expect(rail()).toHaveTextContent('Starting the chat…');
    await userEvent.type(field(), 'And this');
    expect(sendButton()).toBeDisabled();
    const shown: string[] = [];
    const stop = [useChat, useOpen].map((store) =>
      (store as typeof useChat).subscribe(() =>
        queueMicrotask(() => shown.push((field() as HTMLTextAreaElement).value)),
      ),
    );
    await act(async () => answer(opened('7')));
    await vi.waitFor(() => expect(window.location.pathname).toBe('/chats/7'));
    stop.forEach((off) => off());
    expect(new Set(shown)).toEqual(new Set(['And this']));
    expect(commands()).toHaveLength(1);
    // What was written meanwhile goes on in the chat, not in the next new one.
    await vi.waitFor(() => expect(field()).toHaveValue('And this'));
    expect(useChat.getState().drafts.new).toBe('');
  });

  it('goes to the chat when the owner left and came back while it was opening', async () => {
    let answer: (r: Response) => void = () => {};
    commandAnswer = () => new Promise((r) => (answer = r));
    await newChat();
    await write('Hello');
    await vi.waitFor(() => expect(commands()).toHaveLength(1));
    await userEvent.click(screen.getByRole('link', { name: 'Back to chats' }));
    await screen.findByRole('heading', { name: 'Chats' });
    await userEvent.click(screen.getByRole('link', { name: 'New chat' }));
    await screen.findByRole('heading', { name: 'New chat' });
    await act(async () => answer(opened('7')));
    await vi.waitFor(() => expect(window.location.pathname).toBe('/chats/7'));
    await vi.waitFor(() => expect(posted()).toHaveLength(1));
  });

  it('the next one starts fresh', async () => {
    await newChat();
    await settings('Model');
    await userEvent.click(screen.getByRole('button', { name: 'model-small' }));
    await write('Hello');
    await vi.waitFor(() => expect(window.location.pathname).toBe('/chats/7'));
    await userEvent.click(await screen.findByRole('link', { name: 'New chat' }));
    await screen.findByRole('heading', { name: 'New chat' });
    await vi.waitFor(() => expect(rail()).toHaveTextContent('Ready'));
    expect(window.location.pathname).toBe('/new');
    expect(screen.queryByText('Hello')).toBeNull();
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.getByText('work-key · model-large · Agent')).toBeVisible();
  });
});

describe('a new chat’s settings', () => {
  it('have every account, and one that cannot be used is disabled with its reason', async () => {
    await newChat();
    const panel = await settings('Account');
    const choice = (name: RegExp) => panel.getByRole('button', { name });
    expect(choice(/^work-key/)).toHaveAttribute('aria-pressed', 'true');
    expect(choice(/^subscription/)).toBeDisabled();
    expect(choice(/^subscription/)).toHaveTextContent(
      'Claude subscription. Expired: its credential expired. Nothing renews it. Sign in again.',
    );
    expect(choice(/^old-key/)).toBeDisabled();
    // Another agent runs this one, so it can be used, and its models are that agent's.
    expect(choice(/^openai/)).toBeEnabled();
    await userEvent.click(choice(/^openai/));
    await back();
    expect(panel.getByRole('button', { name: 'Model, model-o' })).toBeVisible();
    await userEvent.click(panel.getByRole('button', { name: 'Done' }));
    await write('Hi');
    await vi.waitFor(() => expect(commands()).toHaveLength(1));
    expect(commands()[0]).toMatchObject({
      command: { config: { harness: 'codex', account: 'openai', model: 'model-o' } },
    });
  });

  it('say why no agent here runs an account of that kind', async () => {
    manifests = [CLAUDE];
    await newChat();
    const panel = await settings('Account');
    expect(panel.getByRole('button', { name: /^openai/ })).toHaveTextContent(
      'OpenAI API key. No agent on the Mac runs OpenAI API key accounts.',
    );
  });

  it('ask which agent software only where two run the account', async () => {
    await newChat();
    const panel = await settings();
    expect(panel.queryByRole('button', { name: /^Agent software/ })).toBeNull();
    cleanup();
    manifests = [CLAUDE, { ...CODEX, accounts: { 'anthropic-api-key': ['model-x'] } }];
    await newChat();
    const two = await settings('Agent software');
    await userEvent.click(two.getByRole('button', { name: 'Codex' }));
    await back();
    expect(two.getByRole('button', { name: 'Model, model-x' })).toBeVisible();
  });

  it('set the model, mode, budget and repository the chat opens with', async () => {
    await newChat();
    const panel = await settings('Model');
    expect(panel.getAllByRole('button', { name: /^model-/ }).map((b) => b.textContent)).toEqual([
      'model-large',
      'model-small',
    ]);
    await userEvent.click(panel.getByRole('button', { name: 'model-small' }));
    await back();
    await userEvent.click(panel.getByRole('button', { name: 'Repository, Add repository' }));
    await userEvent.click(panel.getByRole('button', { name: 'project' }));
    await back();
    await userEvent.click(panel.getByRole('button', { name: /^More options/ }));
    await userEvent.click(panel.getByRole('button', { name: 'Ask' }));
    const budget = panel.getByLabelText('Model requests');
    expect(budget).toHaveValue(1000);
    await userEvent.clear(budget);
    await userEvent.type(budget, '50');
    await userEvent.click(panel.getByRole('button', { name: 'Done' }));
    expect(screen.getByText('work-key · model-small · Ask')).toBeVisible();

    await write('Go');
    await vi.waitFor(() => expect(window.location.pathname).toBe('/chats/7'));
    const copy = calls.find((c) => c.url === '/api/working-copies');
    expect(copy?.body).toMatchObject({ repository: 'project' });
    expect(commands()[0]).toMatchObject({
      command: {
        config: {
          model: 'model-small',
          mode: 'ask',
          budget: 50,
          instructions: (await told({ working_copy: true, knowledge: 'latest' })).digest,
          write_roots: [`/copies/project--${String(copy?.body?.request)}`],
        },
      },
    });
  });

  it('keep the choices and the message while the owner looks at another screen', async () => {
    await newChat();
    await settings('Model');
    await userEvent.click(screen.getByRole('button', { name: 'model-small' }));
    await userEvent.type(field(), 'Half a thought');
    await userEvent.click(screen.getByRole('link', { name: 'Back to chats' }));
    await screen.findByRole('heading', { name: 'Chats' });
    await userEvent.click(screen.getByRole('link', { name: 'New chat' }));
    expect(await screen.findByText('work-key · model-small · Agent')).toBeVisible();
    expect(field()).toHaveValue('Half a thought');
  });

  /** A new chat with a repository picked, left and come back to. */
  async function comeBackWithRepository() {
    await newChat();
    await settings('Repository');
    await userEvent.click(screen.getByRole('button', { name: 'project' }));
    await userEvent.click(screen.getByRole('link', { name: 'Back to chats' }));
    await screen.findByRole('heading', { name: 'Chats' });
    await userEvent.click(screen.getByRole('link', { name: 'New chat' }));
    await screen.findByRole('heading', { name: 'New chat' });
  }

  it('do not open a chat on a picked repository the Mac no longer has', async () => {
    await comeBackWithRepository();
    repositoriesAnswer = () => json(200, { repositories: [] });
    await act(() => useOpen.getState().load());
    expect(rail()).toHaveTextContent('project is not set up on the Mac now.');
    await userEvent.type(field(), 'Go');
    expect(sendButton()).toBeDisabled();
    await userEvent.click(screen.getByRole('button', { name: 'Review' }));
    expect(screen.getByRole('button', { name: /^project/ })).toBeDisabled();
    await userEvent.click(screen.getByRole('button', { name: 'No repository' }));
    await userEvent.click(sendButton());
    await vi.waitFor(() => expect(window.location.pathname).toBe('/chats/7'));
    expect(calls.some((c) => c.url === '/api/working-copies')).toBe(false);
  });

  it('show a picked repository, and let it be taken back, when the list cannot be read', async () => {
    await comeBackWithRepository();
    repositoriesAnswer = () => json(503, { error: 'store_unavailable' });
    await act(() => useOpen.getState().load());
    const panel = await settings('Repository');
    expect(panel.getByRole('button', { name: 'project' })).toHaveAttribute('aria-pressed', 'true');
    await userEvent.click(panel.getByRole('button', { name: 'No repository' }));
    await back();
    expect(panel.getByRole('button', { name: 'Repository, Unavailable' })).toBeVisible();
  });

  it('do not take a budget that is no number, and say so beside it', async () => {
    await newChat();
    await userEvent.type(field(), 'Go');
    const panel = await settings('More options');
    await userEvent.clear(panel.getByLabelText('Model requests'));
    expect(panel.getByRole('alert')).toHaveTextContent('above zero');
    expect(sendButton()).toBeDisabled();
    await userEvent.click(panel.getByRole('button', { name: 'Close chat settings' }));
    await userEvent.click(within(rail()).getByRole('button', { name: 'Review' }));
    expect(screen.getByLabelText('Model requests')).toBeVisible();
  });

  it('show the day’s usage beside the budget, and say when the cap is reached', async () => {
    day = { day_count: 12, daily_cap: 2000 };
    await newChat();
    const panel = await settings('More options');
    expect(
      await panel.findByText(/Today: 12 model requests\. Daily cap: 2,000 model requests\./),
    ).not.toHaveTextContent('The cap is reached');
    expect(panel.getByRole('link', { name: 'Accounts and usage' })).toHaveAttribute('href', '/accounts');
    cleanup();
    day = { day_count: 2000, daily_cap: 2000 };
    await newChat();
    expect(await (await settings('More options')).findByText(/The cap is reached/)).toBeVisible();
  });

  it('Escape leaves a page for the rows with the focus on its row, then closes', async () => {
    await newChat();
    await settings('Model');
    expect(screen.getByRole('button', { name: 'Back to chat settings' })).toHaveFocus();
    await userEvent.keyboard('{Escape}');
    expect(screen.getByRole('button', { name: 'Model, model-large' })).toHaveFocus();
    await userEvent.keyboard('{Escape}');
    expect(screen.queryByRole('region', { name: 'Chat settings' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Chat settings' })).toHaveFocus();
  });
});

describe('a new chat’s knowledge', () => {
  const PART = /Your published knowledge did not pass its check on the Mac/;
  const openedWith = () =>
    commands().map((c) => (c?.command as { config: { instructions: string } }).config.instructions);

  it('is said before it opens, with its revision, and the chat opens with it', async () => {
    await newChat();
    expect(rail()).toHaveTextContent('Ready · with your knowledge, 5e1f7ab');
    const panel = await settings('Knowledge');
    expect(panel.getByRole('button', { name: 'Your knowledge' })).toHaveAttribute('aria-pressed', 'true');
    expect(panel.getByText(new RegExp(`Revision ${REVISION}`))).toBeVisible();
    await write('Hello');
    await vi.waitFor(() => expect(window.location.pathname).toBe('/chats/7'));
    expect(openedWith()).toEqual([(await told({ working_copy: false, knowledge: 'latest' })).digest]);
  });

  it('when there is none is said with the reason, and only the owner opens a chat without it', async () => {
    noKnowledge = 'publication_broken';
    await newChat();
    await userEvent.type(field(), 'Hello');
    expect(screen.getByRole('alert')).toHaveTextContent(PART);
    expect(rail()).toHaveTextContent('Your knowledge is not available.');
    expect(sendButton()).toBeDisabled();
    await userEvent.click(screen.getByRole('button', { name: 'Start without it' }));
    expect(screen.queryByRole('alert')).toBeNull();
    expect(rail()).toHaveTextContent('Ready · without your knowledge');
    await userEvent.click(sendButton());
    await vi.waitFor(() => expect(window.location.pathname).toBe('/chats/7'));
    expect(openedWith()).toEqual([NOTHING_DIGEST]);
    // The choice was for that chat: the next one asks again.
    await userEvent.click(await screen.findByRole('link', { name: 'New chat' }));
    expect(await screen.findByRole('button', { name: 'Start without it' })).toBeVisible();
  });

  it('can be tried again once it is there', async () => {
    noKnowledge = 'knowledge_not_checked';
    await newChat();
    noKnowledge = null;
    await userEvent.click(within(rail()).getByRole('button', { name: 'Try again' }));
    await vi.waitFor(() => expect(rail()).toHaveTextContent('with your knowledge, 5e1f7ab'));
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('that went away before Send opens nothing, and gives the message back', async () => {
    await newChat();
    noKnowledge = 'publication_broken';
    await write('Hello');
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('The chat did not open. It can’t start with your knowledge.');
    expect(alert).toHaveTextContent(PART);
    expect(field()).toHaveValue('Hello');
    expect(commands()).toEqual([]);
    await userEvent.click(screen.getByRole('button', { name: 'Start without it' }));
    expect(screen.queryByRole('alert')).toBeNull();
    await userEvent.click(sendButton());
    await vi.waitFor(() => expect(window.location.pathname).toBe('/chats/7'));
  });

  it('that does not match its digest opens nothing, and says so', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    toldAnswer = async (ask) => ({ ...(await told(ask)), text: 'Something else.' });
    await newChat();
    await write('Hello');
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'The chat did not open. The text it would start with changed on its way from the Mac.',
    );
    expect(field()).toHaveValue('Hello');
    expect(commands()).toEqual([]);
    expect(window.location.pathname).toBe('/new');
  });

  it('can be left out, and taken back, in the settings', async () => {
    await newChat();
    const panel = await settings('Knowledge');
    await userEvent.click(panel.getByRole('button', { name: 'No knowledge' }));
    await back();
    expect(panel.getByRole('button', { name: 'Knowledge, None' })).toBeVisible();
    expect(rail()).toHaveTextContent('Ready · without your knowledge');
    await userEvent.click(panel.getByRole('button', { name: 'Knowledge, None' }));
    await userEvent.click(panel.getByRole('button', { name: 'Your knowledge' }));
    expect(rail()).toHaveTextContent('Ready · with your knowledge');
  });
});

describe('a new chat that does not open', () => {
  it('says why, and the message is back in the field', async () => {
    commandAnswer = () => json(409, { refused: { code: 'account_expired' } });
    await newChat();
    await write('Hello');
    const d = describeRefusal({ source: 'command', code: 'account_expired' });
    expect(await screen.findByRole('alert')).toHaveTextContent(
      `The chat did not open. ${d.text} ${d.next}`,
    );
    expect(field()).toHaveValue('Hello');
    expect(screen.queryByText('Hello', { selector: '.msg-bubble *' })).toBeNull();
    expect(posted()).toEqual([]);
    expect(window.location.pathname).toBe('/new');
    expect(sendButton()).toBeEnabled();
  });

  it('after a lost answer offers only Try again, which sends the same command and then the message', async () => {
    commandAnswer = () => json(503, { gateway: { code: 'outcome_unknown' } });
    await newChat();
    const panel = await settings('Repository');
    await userEvent.click(panel.getByRole('button', { name: 'project' }));
    await write('Hello');
    await screen.findByRole('button', { name: 'Try again' });
    // Sending would make a second copy and a second command, and the choices are made.
    expect(field()).toHaveValue('Hello');
    expect(sendButton()).toBeDisabled();
    const locked = await settings('Model');
    expect(locked.getByRole('button', { name: 'model-small' })).toBeDisabled();
    expect(locked.getByText('This setting is locked for this chat.')).toBeVisible();

    commandAnswer = () => opened('7');
    await userEvent.click(screen.getByRole('button', { name: 'Try again' }));
    await vi.waitFor(() => expect(window.location.pathname).toBe('/chats/7'));
    expect(commands()).toHaveLength(2);
    expect(commands()[1]).toEqual(commands()[0]);
    expect(calls.filter((c) => c.url === '/api/working-copies')).toHaveLength(1);
    await vi.waitFor(() =>
      expect(posted()).toEqual([{ id: expect.any(String), session: '7', text: 'Hello' }]),
    );
  });

  it('says what it could not read, and reads it again when asked', async () => {
    const answer = vi.mocked(fetch).getMockImplementation()!;
    let broken = true;
    vi.mocked(fetch).mockImplementation(async (url, init) =>
      broken && String(url) === '/api/manifests'
        ? json(503, { refused: { code: 'read_failed' } })
        : answer(url, init),
    );
    await newChat();
    expect(rail()).toHaveTextContent('Couldn’t read your accounts.');
    await userEvent.type(field(), 'Hello');
    expect(sendButton()).toBeDisabled();
    broken = false;
    await userEvent.click(within(rail()).getByRole('button', { name: 'Try again' }));
    await vi.waitFor(() => expect(sendButton()).toBeEnabled());
  });

  it('without an account that can be used, points at the reasons', async () => {
    manifests = [{ ...CODEX, accounts: { 'anthropic-oauth': ['model-large'] } }];
    await newChat();
    expect(rail()).toHaveTextContent('No account can be used.');
    await userEvent.click(within(rail()).getByRole('button', { name: 'Review' }));
    expect(screen.getByRole('button', { name: /^subscription/ })).toHaveTextContent('Sign in again.');
  });
});

describe('a chat’s controls follow its harness', () => {
  async function runningChat() {
    window.history.pushState({}, '', '/chats/1');
    render(<App />);
    // The list's stream after its read, and the chat's own from the start.
    await vi.waitFor(() =>
      expect(FakeSource.opened.map((o) => o.url).sort()).toEqual([
        '/api/events?after=start',
        '/api/events?after=start&session=1',
      ]),
    );
    const s = script();
    await stream(
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'Hello')),
    );
    return screen.findByLabelText('Message Mitzo');
  }

  it('disables Steer, and says why, on a harness that cannot steer', async () => {
    manifests = [CODEX];
    const field = await runningChat();
    const steer = await screen.findByRole('button', { name: 'Steer current turn' });
    expect(steer).toBeDisabled();
    expect(steer).toHaveAccessibleDescription(MISSING_CAPABILITY.steering);
    expect(screen.getByRole('button', { name: 'Stop generation' })).toHaveAccessibleDescription(
      MISSING_CAPABILITY.interrupt_stops_tools,
    );

    // A message written during the turn goes to the gateway's outbox, as the next turn, never as a steer from here.
    await userEvent.type(field, 'Also this');
    await userEvent.click(screen.getByRole('button', { name: 'Send message' }));
    const posted = calls.filter((c) => c.url === '/api/messages' && c.body).map((c) => c.body);
    expect(posted).toEqual([{ id: expect.any(String), session: '1', text: 'Also this' }]);
    expect(calls.filter((c) => c.url === '/api/command')).toEqual([]);
  });

  it('offers Steer on a harness that can', async () => {
    manifests = [CLAUDE];
    const field = await runningChat();
    await userEvent.type(field, 'Also this');
    const steer = await screen.findByRole('button', { name: 'Steer current turn' });
    expect(steer).toBeEnabled();
    expect(screen.queryByRole('note')).toBeNull();
  });
});
