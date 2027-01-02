// Accounts and usage, and a refused account's item, through the real app,
// stores and gateway client, with only the gateway's HTTP answers and its
// event stream played by the test (docs/app.md slice 24).

import { act, cleanup, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { useAccounts } from '../data/accounts/store';
import { EMPTY_CHATS } from '../data/chat/model';
import { useChat } from '../data/chat/store';
import {
  CHAT_RESET,
  FakeOutbox,
  FakeSource,
  script,
  waitingSession,
  wireView,
} from '../data/chat/test-fixtures';
import type { NeedsYouItem } from '../data/gateway';
import { useNeedsYou } from '../data/needs-you/store';
import { refusedItem, viewOf } from '../data/needs-you/test-fixtures';
import { useOpen } from '../data/open/store';
import { useSession } from '../data/store';

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });

const account = (label: string, over: Record<string, unknown> = {}) => ({
  label,
  kind: 'anthropic-oauth',
  state: 'usable',
  renews: false,
  ...over,
});

let accounts: Record<string, unknown>[];
let day: Record<string, unknown>;
let chats: Record<string, unknown>[];
let items: NeedsYouItem[];
let commands: { id: string; command: Record<string, unknown> }[];
/** How the gateway answers a read, by path; the state above by default. */
let answers: Record<string, () => Response>;
let refuseCommands: string | null;
let outbox: FakeOutbox;

beforeEach(() => {
  accounts = [account('personal'), account('work', { kind: 'anthropic-api-key' })];
  day = { day_count: 1234, daily_cap: 2000 };
  chats = [
    wireView('1', { name: 'Tidy the notes', spent: 7, budget: 200 }),
    wireView('2', { name: 'Fix the build', spent: 190, budget: 200 }),
  ];
  items = [];
  commands = [];
  answers = {};
  refuseCommands = null;
  outbox = new FakeOutbox();
  vi.stubGlobal('EventSource', FakeSource);
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      if (answers[url]) return answers[url]();
      const result = (member: string, value: unknown) =>
        json(200, { result: { cursor: 'c1.1.0', [member]: value } });
      switch (url) {
        case '/api/me':
          return json(200, {
            device: 'iPhone',
            expires_at: 1_900_000_000_000,
            kernel: { state: 'connected', owner: 'o1', generation: 3 },
          });
        case '/api/sessions':
          return json(200, { result: { cursor: 'start', sessions: [] } });
        case '/api/sessions?live_only=true':
          return result('sessions', chats);
        case '/api/accounts':
          return result('accounts', accounts);
        case '/api/installation':
          return result('installation', day);
        case '/api/manifests':
          return result('manifests', [
            {
              harness: 'claude-code',
              capabilities: {
                interrupt_stops_tools: true,
                steering: true,
                resume_across_accounts: false,
              },
              accounts: { 'anthropic-oauth': ['m'], 'anthropic-api-key': ['m'] },
            },
          ]);
        case '/api/accounts/key-tries':
          return json(200, { tries: [] });
        case '/api/repositories':
          return json(200, { repositories: [] });
        case '/api/command': {
          const sent = JSON.parse(String(init?.body));
          commands.push(sent);
          if (refuseCommands) return json(409, { refused: { code: refuseCommands } });
          if (sent.command.method === 'budget.set_cap') {
            day = { day_count: 1234 };
            if (sent.command.value !== null) day.daily_cap = sent.command.value;
          }
          if (sent.command.method === 'budget.set_session') {
            chats = chats.map((c) =>
              c.session === sent.command.session ? { ...c, budget: sent.command.value } : c,
            );
          }
          return json(200, { result: { answer: 'admitted', receipt: { command: 'c', step: 1 } } });
        }
      }
      if (url.startsWith('/api/needs-you')) return json(200, { needs_you: viewOf(items) });
      const routed = outbox.route(url, init);
      return routed ? json(routed.status, routed.body) : json(404, {});
    }),
  );
});

beforeAll(async () => {
  await Promise.all([import('./Accounts'), import('./NeedsYou'), import('./Chats'), import('./More')]);
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  FakeSource.opened = [];
  useChat.setState({ ...EMPTY_CHATS, ...CHAT_RESET });
  useNeedsYou.setState({ view: null, failure: null });
  useOpen.setState({ manifests: { state: 'idle' }, accounts: { state: 'idle' }, harnessOf: {} });
  useSession.setState({ auth: { state: 'checking' }, kernel: null });
  window.history.pushState({}, '', '/');
});

async function open(path: string) {
  window.history.pushState({}, '', path);
  render(<App />);
  await vi.waitFor(() => expect(FakeSource.opened).toHaveLength(1));
}

const today = () => screen.findByRole('region', { name: 'Today' });

describe('the accounts screen', () => {
  it('shows the kernel’s own counts: the day against its cap, and each chat against its budget', async () => {
    await open('/accounts');
    const t = await today();
    expect(await within(t).findByText('1,234 model requests')).toBeInTheDocument();
    expect(t).toHaveTextContent('Daily cap: 2,000 model requests.');
    const rows = within(screen.getByRole('region', { name: 'Chats' })).getAllByRole('listitem');
    // The chat that has used most comes first.
    expect(rows).toHaveLength(2);
    expect(rows[0]).toHaveTextContent(/^Fix the build190 of 200 model requests/);
    expect(rows[1]).toHaveTextContent(/^Tidy the notes7 of 200 model requests/);
    expect(within(rows[0]).getByRole('link')).toHaveAttribute('href', '/chats/2');
    expect(screen.getByText(/not for each account/)).toBeInTheDocument();
  });

  it('reads the counts again as the event stream moves on, never working them out', async () => {
    await open('/accounts');
    await within(await today()).findByText('1,234 model requests');
    day = { day_count: 1235, daily_cap: 2000 };
    await act(async () => {
      FakeSource.latest().send(...waitingSession(script()));
      await new Promise((r) => setTimeout(r, 30));
    });
    expect(await screen.findByText('1,235 model requests')).toBeInTheDocument();
  });

  it('sets, changes and removes the daily cap, each one command that the kernel admits', async () => {
    day = { day_count: 1234 };
    await open('/accounts');
    const user = userEvent.setup();
    const t = await today();
    expect(await within(t).findByText('No daily cap.')).toBeInTheDocument();
    expect(within(t).queryByRole('button', { name: 'Remove the cap' })).toBeNull();
    expect(within(t).getByRole('button', { name: 'Set the cap' })).toBeDisabled();

    await user.type(within(t).getByLabelText('Set a daily cap'), '3000');
    await user.click(within(t).getByRole('button', { name: 'Set the cap' }));
    expect(await within(t).findByText('The daily cap is now 3,000 model requests.')).toBeInTheDocument();
    expect(await within(t).findByText('Daily cap: 3,000 model requests.')).toBeInTheDocument();

    await user.type(within(t).getByLabelText('Change the daily cap'), '4000');
    await user.click(within(t).getByRole('button', { name: 'Change the cap' }));
    expect(await within(t).findByText('Daily cap: 4,000 model requests.')).toBeInTheDocument();

    await user.click(within(t).getByRole('button', { name: 'Remove the cap' }));
    expect(await within(t).findByText('No daily cap.')).toBeInTheDocument();
    expect(commands.map((c) => c.command)).toEqual([
      { method: 'budget.set_cap', value: 3000 },
      { method: 'budget.set_cap', value: 4000 },
      { method: 'budget.set_cap', value: null },
    ]);
    expect(new Set(commands.map((c) => c.id)).size).toBe(3);
  });

  it('a refused change says why and claims nothing', async () => {
    refuseCommands = 'storage_failed';
    await open('/accounts');
    const user = userEvent.setup();
    const t = await today();
    await user.click(await within(t).findByRole('button', { name: 'Remove the cap' }));
    expect(await within(t).findByRole('alert')).toHaveTextContent('could not write its log');
    expect(t).toHaveTextContent('Daily cap: 2,000 model requests.');
    expect(within(t).queryByText('The daily cap is removed.')).toBeNull();
  });

  it('raises an open chat’s budget before it runs out', async () => {
    chats[0].session_revision = 9;
    await open('/accounts');
    const user = userEvent.setup();
    const form = await screen.findByRole('form', { name: 'Budget of Tidy the notes' });
    await user.click(screen.getAllByText('Change the budget')[1]);
    const input = within(form).getByLabelText('New budget in total');
    const set = within(form).getByRole('button', { name: 'Set the budget' });
    await user.type(input, '0');
    expect(set).toBeDisabled();
    // A number the chat has already passed is allowed, and says what it does.
    await user.clear(input);
    await user.type(input, '7');
    expect(form).toHaveTextContent('already used 7 model requests, so its next one would be refused');
    await user.clear(input);
    await user.type(input, '1500');
    expect(form).not.toHaveTextContent('would be refused');
    await user.click(set);
    expect(await within(form).findByText('The budget is now 1,500 model requests.')).toBeVisible();
    expect(await screen.findByText('7 of 1,500 model requests')).toBeVisible();
    expect(commands.map((c) => c.command)).toEqual([
      { method: 'budget.set_session', session: '1', expect: 9, value: 1500 },
    ]);
  });

  it('a chat that moved on meanwhile refuses the budget, says so, and the next try names its new revision', async () => {
    refuseCommands = 'stale';
    await open('/accounts');
    const user = userEvent.setup();
    const form = await screen.findByRole('form', { name: 'Budget of Fix the build' });
    await user.click(screen.getAllByText('Change the budget')[0]);
    await user.type(within(form).getByLabelText('New budget in total'), '500');
    chats[1].session_revision = 12;
    await user.click(within(form).getByRole('button', { name: 'Set the budget' }));
    expect(await within(form).findByRole('alert')).toHaveTextContent('The session changed');
    expect(within(form).getByLabelText('New budget in total')).toHaveValue(500);
    expect(screen.getByText('190 of 200 model requests')).toBeVisible();
    refuseCommands = null;
    await vi.waitFor(() =>
      expect(useAccounts.getState().chats.value?.find((c) => c.session === '2')?.revision).toBe(12),
    );
    await user.click(within(form).getByRole('button', { name: 'Set the budget' }));
    expect(await within(form).findByText('The budget is now 500 model requests.')).toBeVisible();
    expect(commands[1].command).toMatchObject({ expect: 12, value: 500 });
  });

  it('names a read that failed and keeps the others', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    answers['/api/installation'] = () => json(503, { gateway: { code: 'kernel_unreachable' } });
    answers['/api/accounts'] = () => json(200, { result: { cursor: 'c1.1.0', accounts: [{}] } });
    await open('/accounts');
    expect(await within(await today()).findByRole('alert')).toHaveTextContent('Couldn’t read today’s usage.');
    // An answer that does not fit is refused, never shown in part.
    expect(
      within(screen.getByRole('region', { name: 'Accounts' })).getByRole('alert'),
    ).toHaveTextContent('Couldn’t read the accounts.');
    expect(screen.getByRole('link', { name: 'Fix the build' })).toBeInTheDocument();
  });

  it('an expired account, and one its provider refused, each say to sign in again', async () => {
    accounts = [
      account('old', { state: 'expired', expiry: 1_700_000_000_000 }),
      account('personal'),
      account('work', { kind: 'anthropic-api-key' }),
    ];
    items = [refusedItem('1', 'personal')];
    await open('/accounts');
    const row = (name: string) => screen.findByRole('listitem', { name });
    expect(await row('old')).toHaveTextContent('Expired. Nothing renews it.');
    expect(within(await row('old')).getByRole('group')).toHaveAttribute('open');
    const personal = await row('personal');
    await vi.waitFor(() =>
      expect(personal).toHaveTextContent('The model provider refused the credential.'),
    );
    expect(personal).not.toHaveTextContent('Ready to use');
    expect(within(personal).getByRole('group')).toHaveAttribute('open');
    expect(personal).toHaveTextContent('enrol personal --kind anthropic-oauth');
    expect(await row('work')).toHaveTextContent('Ready to use');
    expect(within(await row('work')).getByRole('group')).not.toHaveAttribute('open');
  });

  it('shows an account whose saved file can’t be used, and the others as they are', async () => {
    const broken = (label: string, over: Record<string, unknown>) => ({
      label,
      renews: false,
      ...over,
    });
    accounts = [
      broken('cut-off', { state: 'unreadable', reason: 'damaged', credential: 'unreadable' }),
      broken('later', { state: 'unknown', reason: 'newer', kind: 'openai-api-key' }),
      broken('open', { state: 'unreadable', reason: 'exposed', credential: 'unreadable' }),
      account('work', { kind: 'anthropic-api-key' }),
    ];
    // An earlier refusal by the provider hides none of it.
    items = [refusedItem('1', 'open')];
    await open('/accounts');
    const row = (name: string) => screen.findByRole('listitem', { name });
    const cut = await row('cut-off');
    expect(cut).toHaveTextContent('Kind not known');
    expect(cut).toHaveTextContent('Its saved file is damaged. No chat can start on it.');
    // Enrolling again under its name is refused while the file is there.
    expect(within(cut).queryByRole('group')).toBeNull();
    expect(await row('later')).toHaveTextContent('OpenAI API key');
    expect(await row('later')).toHaveTextContent('A newer version of Mitzo saved it');
    const exposed = await row('open');
    await vi.waitFor(() =>
      expect(exposed).toHaveTextContent('The model provider refused the credential.'),
    );
    expect(exposed).toHaveTextContent('Treat the key as leaked');
    expect(within(exposed).queryByRole('group')).toBeNull();
    expect(await row('work')).toHaveTextContent('Ready to use');
  });

  it.each([
    ['a usable account with no kind', { state: 'usable' }],
    ['an unreadable account that does not say why', { state: 'unreadable' }],
    ['a state it does not know', { state: 'locked', kind: 'openai-api-key', reason: 'x' }],
  ])('refuses an answer with %s', async (_, over) => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    accounts = [account('personal'), { label: 'odd', renews: false, ...over }];
    await open('/accounts');
    const region = await screen.findByRole('region', { name: 'Accounts' });
    expect(await within(region).findByRole('alert')).toHaveTextContent(
      'Couldn’t read the accounts.',
    );
  });

  it('forgets everything when it closes', async () => {
    await open('/accounts');
    await within(await today()).findByText('1,234 model requests');
    await userEvent.click(screen.getByRole('link', { name: 'More' }));
    await screen.findByRole('heading', { name: 'More' });
    // The screen left clears its reads just after the next one shows.
    await vi.waitFor(() =>
      expect(useAccounts.getState().day).toEqual({ value: null, refusal: null }),
    );
  });
});

describe('a refused account in Needs you', () => {
  it('says which account, how to sign in again, and continues the chat on another one', async () => {
    items = [refusedItem('1', 'personal')];
    accounts.push(account('old', { state: 'expired' }));
    await open('/needs-you');
    const user = userEvent.setup();
    const item = await screen.findByRole('listitem');
    expect(item).toHaveTextContent('The model provider refused the credential. Account: personal.');
    expect(item).toHaveTextContent('Sign in again on the Mac, then restart the agent.');
    expect(within(item).getByRole('link', { name: 'Show me how' })).toHaveAttribute('href', '/accounts');
    expect(within(item).getByRole('button', { name: 'Restart the agent' })).toBeInTheDocument();

    await user.click(within(item).getByRole('button', { name: 'Continue on another account' }));
    // The account it is on is not offered; one that cannot be used says why.
    const work = await within(item).findByRole('radio', { name: /^work/ });
    expect(within(item).queryByRole('radio', { name: /^personal/ })).toBeNull();
    expect(within(item).getByRole('radio', { name: /^old/ })).toBeDisabled();
    expect(item).toHaveTextContent('The agent starts fresh');
    const go = within(item).getByRole('button', { name: 'Continue there' });
    expect(go).toBeDisabled();
    await user.click(work);
    await user.click(go);
    expect(await within(item).findByRole('status')).toHaveTextContent(
      'This chat continues on work with your next message.',
    );
    expect(commands.map((c) => c.command)).toEqual([
      { method: 'session.restart', session: '1', expect: 4, start: 'fresh', account: 'work' },
    ]);
  });

  it('a refused restart says why, and the choice stays', async () => {
    refuseCommands = 'account_expired';
    items = [refusedItem('1', 'personal')];
    await open('/needs-you');
    const user = userEvent.setup();
    const item = await screen.findByRole('listitem');
    await user.click(within(item).getByRole('button', { name: 'Continue on another account' }));
    await user.click(await within(item).findByRole('radio', { name: /^work/ }));
    await user.click(within(item).getByRole('button', { name: 'Continue there' }));
    expect(await within(item).findByRole('alert')).toHaveTextContent('credential has expired');
    expect(within(item).getByRole('radio', { name: /^work/ })).toBeChecked();
  });

  it('with no other account, says so and offers nothing to send', async () => {
    accounts = [account('personal')];
    items = [refusedItem('1', 'personal')];
    await open('/needs-you');
    const item = await screen.findByRole('listitem');
    await userEvent.click(within(item).getByRole('button', { name: 'Continue on another account' }));
    expect(await within(item).findByText('No other account is enrolled.')).toBeInTheDocument();
    expect(within(item).queryByRole('button', { name: 'Continue there' })).toBeNull();
  });
});
