// Opening a chat end to end through the client (slice 13): the real app,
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
import { MISSING_CAPABILITY } from '../data/open/picker';
import { NO_INSTRUCTIONS, WORKING_COPY_INSTRUCTIONS, useOpen } from '../data/open/store';
import { ACCOUNTS, CLAUDE, CODEX, json, opened } from '../data/open/test-fixtures';
import { describeRefusal } from '../data/refusals';
import { useSession } from '../data/store';

interface Call {
  url: string;
  body?: Record<string, unknown>;
}

let calls: Call[];
let manifests: unknown[];
/** The kernel's count for the day, and its cap. */
let day: Record<string, number>;
let commandAnswer: () => Response;

/** The gateway's outbox and holds. */
let outbox: FakeOutbox;

beforeEach(() => {
  calls = [];
  day = { day_count: 12 };
  manifests = [CLAUDE, CODEX];
  commandAnswer = () => opened('7');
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
        case '/api/repositories':
          return json(200, { repositories: [{ name: 'project' }] });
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
  await Promise.all([import('./Chat'), import('./Chats'), import('./NewChat')]);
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
  useOpen.setState({
    manifests: { state: 'idle' },
    accounts: { state: 'idle' },
    repositories: { state: 'idle' },
    harnessOf: {},
    attempt: null,
  });
  useSession.setState({ auth: { state: 'checking' }, kernel: null });
  window.history.pushState({}, '', '/');
});

async function sheet() {
  window.history.pushState({}, '', '/new');
  render(<App />);
  return screen.findByRole('form', { name: 'New chat' });
}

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

describe('the new-chat sheet', () => {
  it('shows the day’s usage beside the budget, and says when the cap is reached', async () => {
    day = { day_count: 12, daily_cap: 2000 };
    const form = await sheet();
    expect(within(form).getByLabelText('Model requests')).toHaveValue(1000);
    expect(
      await within(form).findByText(/Today: 12 model requests\. Daily cap: 2,000 model requests\./),
    ).not.toHaveTextContent('The cap is reached');
    expect(within(form).getByRole('link', { name: 'Accounts and usage' })).toHaveAttribute(
      'href',
      '/accounts',
    );
    cleanup();
    FakeSource.opened = [];
    day = { day_count: 2000, daily_cap: 2000 };
    expect(await within(await sheet()).findByText(/The cap is reached/)).toBeVisible();
  });

  it('offers exactly the manifests’ choices, and an unusable account disabled with its reason', async () => {
    const form = await sheet();
    const harness = await within(form).findByRole('group', { name: 'Harness' });
    expect(within(harness).getAllByRole('radio').map((r) => (r as HTMLInputElement).value)).toEqual([
      'claude-code',
      'codex',
    ]);

    const accounts = within(form).getByRole('group', { name: 'Account' });
    const expired = within(accounts).getByRole('radio', { name: /subscription/ });
    expect(expired).toBeDisabled();
    expect(expired).toHaveAccessibleDescription(
      'Claude subscription · Expired: its credential expired. Nothing renews it. Sign in again.',
    );
    expect(within(accounts).getByRole('radio', { name: /old-key/ })).toBeDisabled();
    expect(within(accounts).getByRole('radio', { name: /openai/ })).toHaveAccessibleDescription(
      'OpenAI API key · claude-code does not take OpenAI API key accounts.',
    );
    expect(within(accounts).getByRole('radio', { name: /work-key/ })).toBeChecked();

    // The models are the manifest's list for the account's kind, and only those.
    const models = within(form).getByRole('group', { name: 'Model' });
    expect(within(models).getAllByRole('radio').map((r) => (r as HTMLInputElement).value)).toEqual([
      'model-large',
      'model-small',
    ]);

    // Another harness: its own accounts and models, and what it cannot do, said.
    await userEvent.click(within(harness).getByRole('radio', { name: 'codex' }));
    expect(within(form).getByRole('radio', { name: /openai/ })).toBeChecked();
    expect(within(form).getByRole('radio', { name: /work-key/ })).toBeDisabled();
    expect(
      within(within(form).getByRole('group', { name: 'Model' }))
        .getAllByRole('radio')
        .map((r) => (r as HTMLInputElement).value),
    ).toEqual(['model-o']);
    const cannot = within(form).getByRole('list', { name: 'What this harness cannot do' });
    expect(cannot).toHaveTextContent(MISSING_CAPABILITY.steering);
    expect(cannot).toHaveTextContent(MISSING_CAPABILITY.interrupt_stops_tools);
  });

  it('shows names, and identifiers only under Details', async () => {
    const form = await sheet();
    await within(form).findByRole('group', { name: 'Harness' });
    const digest = within(form).getByText(NO_INSTRUCTIONS);
    const details = digest.closest('details');
    expect(details).not.toBeNull();
    expect(details).not.toHaveAttribute('open');
    // Outside Details, no digest and no kernel identifier.
    const outside = form.cloneNode(true) as HTMLElement;
    outside.querySelector('details')?.remove();
    expect(outside.textContent).not.toMatch(/sha256:|id-\d|\/copies\//);
  });

  it("says that a chat on a repository is told to read the repository's instructions", async () => {
    const form = await sheet();
    await within(form).findByRole('group', { name: 'Harness' });
    expect(form).toHaveTextContent('this chat opens without standing instructions');
    expect(within(form).queryByText(WORKING_COPY_INSTRUCTIONS.text)).toBeNull();

    await userEvent.selectOptions(within(form).getByRole('combobox'), 'project');
    expect(form).toHaveTextContent("told to read its repository's AGENTS.md and CLAUDE.md first");
    expect(form).not.toHaveTextContent('opens without standing instructions');
    const details = within(form).getByText(WORKING_COPY_INSTRUCTIONS.text).closest('details');
    expect(details).toHaveTextContent(WORKING_COPY_INSTRUCTIONS.digest);
    expect(details).not.toHaveTextContent(NO_INSTRUCTIONS);
  });

  it('opens a chat on a repository with its own working copy, and goes to it', async () => {
    const form = await sheet();
    await within(form).findByRole('group', { name: 'Harness' });
    await userEvent.selectOptions(within(form).getByRole('combobox'), 'project');
    await userEvent.click(within(form).getByRole('button', { name: 'Open chat' }));

    await vi.waitFor(() => expect(window.location.pathname).toBe('/chats/7'));
    const copy = calls.find((c) => c.url === '/api/working-copies');
    const command = calls.find((c) => c.url === '/api/command');
    expect(copy?.body).toMatchObject({ repository: 'project' });
    expect(command?.body).toMatchObject({
      owner: 'o1',
      generation: 3,
      command: {
        method: 'session.open',
        config: {
          harness: 'claude-code',
          account: 'work-key',
          model: 'model-large',
          mode: 'agent',
          budget: 1000,
          instructions: WORKING_COPY_INSTRUCTIONS.digest,
          write_roots: [`/copies/project--${String(copy?.body?.request)}`],
        },
      },
    });
  });

  it('after a lost answer, offers only Try again, which sends the same command', async () => {
    commandAnswer = () => json(503, { gateway: { code: 'outcome_unknown' } });
    const form = await sheet();
    await within(form).findByRole('group', { name: 'Harness' });
    await userEvent.selectOptions(within(form).getByRole('combobox'), 'project');
    await userEvent.click(within(form).getByRole('button', { name: 'Open chat' }));
    await within(form).findByRole('button', { name: 'Try again' });
    // Open chat would make a second copy and a second command: not offered.
    expect(within(form).getByRole('button', { name: 'Open chat' })).toBeDisabled();

    commandAnswer = () => opened('7');
    await userEvent.click(within(form).getByRole('button', { name: 'Try again' }));
    await vi.waitFor(() => expect(window.location.pathname).toBe('/chats/7'));
    const sent = calls.filter((c) => c.url === '/api/command').map((c) => c.body);
    expect(sent).toHaveLength(2);
    expect(sent[1]).toEqual(sent[0]);
    expect(calls.filter((c) => c.url === '/api/working-copies')).toHaveLength(1);
  });

  it('shows a fresh sheet on the next visit, without the last chat’s identifiers', async () => {
    const form = await sheet();
    await within(form).findByRole('group', { name: 'Harness' });
    await userEvent.click(within(form).getByRole('button', { name: 'Open chat' }));
    await vi.waitFor(() => expect(window.location.pathname).toBe('/chats/7'));

    // The URL changes before the screen does, and both links are on more than
    // one screen: wait for each screen, so a click never lands on the last one.
    await screen.findByRole('heading', { name: 'Conversation' });
    await userEvent.click(screen.getByRole('link', { name: 'Back to chats' }));
    await screen.findByRole('heading', { name: 'Chats' });
    await userEvent.click(screen.getByRole('link', { name: 'New chat' }));
    const again = await screen.findByRole('form', { name: 'New chat' });
    await within(again).findByRole('group', { name: 'Harness' });
    expect(within(again).queryByText('Command ID')).toBeNull();
    expect(within(again).queryByText('Session')).toBeNull();
    expect(within(again).queryByRole('alert')).toBeNull();
    expect(within(again).getByRole('button', { name: 'Open chat' })).toBeEnabled();
  });

  it('shows the reason when the kernel refuses the open', async () => {
    commandAnswer = () => json(409, { refused: { code: 'account_expired' } });
    const form = await sheet();
    await within(form).findByRole('group', { name: 'Harness' });
    await userEvent.click(within(form).getByRole('button', { name: 'Open chat' }));
    const alert = await within(form).findByRole('alert');
    const d = describeRefusal({ source: 'command', code: 'account_expired' });
    expect(alert).toHaveTextContent(`The chat did not open. ${d.text} ${d.next}`);
    expect(window.location.pathname).toBe('/new');
  });

  it('says which source it could not check, and never shows an empty picker as if nothing existed', async () => {
    vi.mocked(fetch).mockImplementation(async (url) =>
      String(url) === '/api/me'
        ? json(200, {
            device: 'iPhone',
            expires_at: 1_900_000_000_000,
            kernel: { state: 'connected', owner: 'o1', generation: 3 },
          })
        : String(url) === '/api/manifests'
          ? json(503, { refused: { code: 'read_failed' } })
          : String(url).startsWith('/api/needs-you')
            ? json(200, { needs_you: { sources: [], items: [] } })
            : String(url) === '/api/sessions'
              ? json(200, { result: { cursor: 'start', sessions: [] } })
              : json(200, { result: { cursor: 'start', accounts: ACCOUNTS }, repositories: [] }),
    );
    const form = await sheet();
    const alert = await within(form).findByRole('alert');
    expect(alert).toHaveTextContent('Couldn’t check the harnesses.');
    expect(within(form).getByRole('button', { name: 'Open chat' })).toBeDisabled();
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
