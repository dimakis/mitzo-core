// Adding an API key from a signed-in device (docs/app.md slice 24;
// docs/harnesses.md section 5.8), through the real app, stores and gateway
// client, with only the gateway's HTTP answers and its event stream played
// by the test. Every key is made up as the test runs.

import { act, cleanup, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { useAccounts } from '../data/accounts/store';
import { useKeyTries } from '../data/accounts/tries';
import { EMPTY_CHATS } from '../data/chat/model';
import { useChat } from '../data/chat/store';
import { CHAT_RESET, FakeOutbox, FakeSource } from '../data/chat/test-fixtures';
import { useNeedsYou } from '../data/needs-you/store';
import { viewOf } from '../data/needs-you/test-fixtures';
import { useOpen } from '../data/open/store';
import { useSession } from '../data/store';

const PATH = '/api/accounts/add-key';

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });

const madeUpKey = () =>
  `sk-ant-api03-${crypto.randomUUID().replaceAll('-', '')}${crypto.randomUUID().slice(0, 8)}`;

const account = (label: string, over: Record<string, unknown> = {}) => ({
  label,
  kind: 'anthropic-api-key',
  state: 'usable',
  renews: false,
  ...over,
});

const aTry = (id: number, over: Record<string, unknown> = {}) => ({
  id,
  at: 1_790_000_000_000 + id,
  device: 'laptop',
  this: false,
  label: 'work',
  kind: 'anthropic-api-key',
  answer: 'added',
  unseen: true,
  ...over,
});

let accounts: Record<string, unknown>[];
/** The members of the accounts answer besides the list. */
let refreshed: unknown;
let tries: Record<string, unknown>[];
/** How the gateway answers a request, by method and path; the state above by default. */
let answers: Record<string, () => Response | Promise<Response>>;
let calls: { url: string; init?: RequestInit }[];
let logged: unknown[][];
let outbox: FakeOutbox;

beforeEach(() => {
  accounts = [account('home', { kind: 'anthropic-oauth' })];
  refreshed = true;
  tries = [];
  answers = {};
  calls = [];
  logged = [];
  outbox = new FakeOutbox();
  let forms = 0;
  for (const level of ['log', 'info', 'warn', 'error', 'debug'] as const) {
    vi.spyOn(console, level).mockImplementation((...a: unknown[]) => void logged.push(a));
  }
  vi.stubGlobal('EventSource', FakeSource);
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      calls.push({ url, init });
      const played = answers[`${init?.method ?? 'GET'} ${url}`];
      if (played) return played();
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
          return result('sessions', []);
        case '/api/accounts':
          return json(200, { result: { cursor: 'c1.1.0', accounts, refreshed } });
        case '/api/installation':
          return result('installation', { day_count: 0 });
        case '/api/manifests':
          return result('manifests', [{ accounts: { 'anthropic-api-key': ['m'] } }]);
        case PATH: {
          if (init?.method !== 'POST') return json(200, { form: `form-${++forms}` });
          const { label, kind } = JSON.parse(String(init.body));
          accounts.push(account(label, { kind, added_at: 1_790_000_000_000, added_by: 'client' }));
          return json(200, { result: { ready: true } });
        }
        case '/api/accounts/key-tries':
          return json(200, { tries });
        case '/api/accounts/key-tries/seen': {
          const { ids } = JSON.parse(String(init?.body));
          tries = tries.map((t) => (ids.includes(t.id) ? { ...t, unseen: false } : t));
          return json(200, {});
        }
      }
      if (url.startsWith('/api/needs-you')) return json(200, { needs_you: viewOf([]) });
      const routed = outbox.route(url, init);
      return routed ? json(routed.status, routed.body) : json(404, {});
    }),
  );
});

beforeAll(async () => {
  await Promise.all([import('./Accounts'), import('./Today'), import('./More')]);
});

const visibility = (state: 'visible' | 'hidden') => {
  Object.defineProperty(document, 'visibilityState', { configurable: true, value: state });
  document.dispatchEvent(new Event('visibilitychange'));
};

afterEach(() => {
  cleanup();
  Reflect.deleteProperty(document, 'visibilityState');
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  FakeSource.opened = [];
  useChat.setState({ ...EMPTY_CHATS, ...CHAT_RESET });
  useNeedsYou.setState({ view: null, failure: null });
  useOpen.setState({ manifests: { state: 'idle' }, accounts: { state: 'idle' }, harnessOf: {} });
  useSession.setState({ auth: { state: 'checking' }, kernel: null });
  localStorage.clear();
  sessionStorage.clear();
  window.history.pushState(null, '', '/');
});

async function open(path = '/accounts') {
  window.history.pushState(window.history.state, '', path);
  render(<App />);
  await vi.waitFor(() => expect(FakeSource.opened).toHaveLength(1));
}

const form = () => screen.getByRole('form', { name: 'Add an API key' });
const nameField = () => within(form()).getByLabelText('Name') as HTMLInputElement;
const keyField = () => within(form()).getByLabelText('Key') as HTMLInputElement;
const addButton = () => within(form()).getByRole('button', { name: 'Add the key' });
const posts = () => calls.filter((c) => c.url === PATH && c.init?.method === 'POST');

async function openForm(user: ReturnType<typeof userEvent.setup>) {
  await screen.findByRole('listitem', { name: 'home' });
  await user.click(screen.getByRole('button', { name: 'Add an API key' }));
}

async function fill(user: ReturnType<typeof userEvent.setup>, label: string, key: string) {
  if (label !== '') {
    await user.clear(nameField());
    await user.type(nameField(), label);
  }
  await user.click(keyField());
  await user.paste(key);
}

describe('the form', () => {
  it('sends the key once, on its own route, and says when it can be used', async () => {
    await open();
    const user = userEvent.setup();
    await openForm(user);
    const key = madeUpKey();
    await fill(user, 'work', ` ${key}\n`);
    // Password managers, autofill and the keyboard are told to leave it alone.
    expect(keyField()).toHaveAttribute('type', 'password');
    expect(keyField()).toHaveAttribute('autocomplete', 'off');
    expect(keyField()).toHaveAttribute('spellcheck', 'false');
    expect(keyField()).not.toHaveAttribute('name');
    let field = '';
    answers[`GET ${PATH}`] = () => {
      field = keyField().value;
      return json(200, { form: 'one-use' });
    };
    await user.click(addButton());
    expect(await within(form()).findByRole('status')).toHaveTextContent(
      'work is added and ready to use.',
    );
    // It left the field before the first request.
    expect(field).toBe('');
    expect(keyField()).toHaveValue('');
    expect(nameField()).toHaveValue('');
    expect(posts()).toHaveLength(1);
    const { init } = posts()[0];
    expect(JSON.parse(String(init?.body))).toEqual({
      label: 'work',
      kind: 'anthropic-api-key',
      value: key,
    });
    expect(new Headers(init?.headers).get('x-mitzo-form')).toBe('one-use');
    expect(init).toMatchObject({
      cache: 'no-store',
      credentials: 'same-origin',
      redirect: 'error',
      referrerPolicy: 'no-referrer',
    });
    const row = await screen.findByRole('listitem', { name: 'work' });
    expect(row).toHaveTextContent('from a signed-in device');
  });

  it('starts empty and closed, whatever the link that opened the page says', async () => {
    const bad = { label: 'work', kind: 'openai-api-key', value: madeUpKey(), open: true };
    window.history.replaceState({ usr: bad }, '');
    await open(`/accounts?${new URLSearchParams({ ...bad, open: '1' })}#${bad.value}`);
    await screen.findByRole('listitem', { name: 'home' });
    expect(screen.queryByRole('form', { name: 'Add an API key' })).toBeNull();
    await openForm(userEvent.setup());
    expect(nameField()).toHaveValue('');
    expect(keyField()).toHaveValue('');
    expect(within(form()).getByLabelText('Kind')).toHaveValue('anthropic-api-key');
  });

  it('offers only adding, for the two kinds a device may add', async () => {
    accounts.push(account('work'));
    await open();
    const user = userEvent.setup();
    await openForm(user);
    const kinds = within(form()).getAllByRole('option');
    expect(kinds.map((o) => o.textContent)).toEqual(['Anthropic API key', 'OpenAI API key']);
    expect(screen.queryByRole('button', { name: /replace|remove/i })).toBeNull();
    // No admitted harness takes the second.
    expect(form()).not.toHaveTextContent('no chat could use it yet');
    await user.selectOptions(within(form()).getByLabelText('Kind'), 'OpenAI API key');
    expect(form()).toHaveTextContent('no chat could use it yet');
  });

  it('checks the name before anything is sent', async () => {
    await open();
    const user = userEvent.setup();
    await openForm(user);
    await fill(user, '', madeUpKey());
    expect(addButton()).toBeDisabled();
    for (const [name, why] of [
      ['home', 'That name is taken. Choose another.'],
      [madeUpKey(), 'That looks like a key.'],
      ['my key', 'with no space'],
      ['.work', 'don’t start with a dot'],
      ['a'.repeat(65), '64 characters or fewer'],
    ]) {
      await user.clear(nameField());
      await user.type(nameField(), name);
      expect(form()).toHaveTextContent(why);
      expect(addButton()).toBeDisabled();
      await user.type(nameField(), '{Enter}');
    }
    expect(calls.filter((c) => c.url === PATH)).toHaveLength(0);
  });

  it('is not sent until the accounts have been read', async () => {
    answers['GET /api/accounts'] = () => json(503, { gateway: { code: 'kernel_unreachable' } });
    await open();
    const user = userEvent.setup();
    await user.click(await screen.findByRole('button', { name: 'Add an API key' }));
    await fill(user, 'work', madeUpKey());
    expect(addButton()).toBeDisabled();
    expect(form()).toHaveTextContent('once your accounts have been read');
  });
});

describe('the field is cleared', () => {
  const ways: [string, () => void][] = [
    ['when the app goes to the background', () => visibility('hidden')],
    ['when the page is left', () => window.dispatchEvent(new Event('pagehide'))],
    ['when the browser freezes the page', () => document.dispatchEvent(new Event('freeze'))],
    ['when the browser brings a kept page back', () => window.dispatchEvent(new Event('pageshow'))],
  ];
  it.each(ways)('%s', async (_, leave) => {
    await open();
    const user = userEvent.setup();
    await openForm(user);
    await fill(user, 'work', madeUpKey());
    expect(addButton()).toBeEnabled();
    act(leave);
    expect(keyField()).toHaveValue('');
    expect(addButton()).toBeDisabled();
    // What is not secret stays.
    expect(nameField()).toHaveValue('work');
  });

  it('when the form is closed, and when the owner goes to another screen', async () => {
    await open();
    const user = userEvent.setup();
    for (const away of [
      () => within(form()).getByRole('button', { name: 'Close' }),
      () => screen.getByRole('link', { name: 'More' }),
    ]) {
      await openForm(user);
      await fill(user, 'work', madeUpKey());
      const field = keyField();
      expect(field.value).not.toBe('');
      await user.click(away());
      // The screen that is left goes just after the next one shows.
      await vi.waitFor(() => expect(field.isConnected).toBe(false));
      expect(field.value).toBe('');
    }
    expect(posts()).toHaveLength(0);
  });
});

describe('an answer that settles it', () => {
  const refused = (status: number, code: string, member?: string) =>
    json(status, { refused: { code, ...(member ? { member } : {}) } });
  const cases: [string, () => Response, string][] = [
    ['ready: false', () => json(200, { result: { ready: false } }), 'It can’t be used yet.'],
    ['store_failed', () => refused(503, 'store_failed'), 'The key was not saved. The Mac couldn’t store it.'],
    ['invalid', () => refused(400, 'invalid', 'value'), 'That isn’t a key of the kind you chose.'],
    ['forbidden', () => refused(403, 'forbidden'), 'The key was not saved.'],
    [
      'no kernel',
      () => json(503, { gateway: { code: 'kernel_unreachable' } }),
      'The key was not saved. The gateway cannot reach the kernel.',
    ],
  ];
  it.each(cases)('%s', async (_, answer, text) => {
    answers[`POST ${PATH}`] = answer;
    await open();
    const user = userEvent.setup();
    await openForm(user);
    await fill(user, 'work', madeUpKey());
    await user.click(addButton());
    await vi.waitFor(() => expect(form()).toHaveTextContent(text));
    expect(keyField()).toHaveValue('');
    expect(form()).not.toHaveTextContent('may have been saved');
    expect(posts()).toHaveLength(1);
  });

  it('a name that is taken is a plain refusal, with no offer to replace', async () => {
    answers[`POST ${PATH}`] = () => {
      accounts.push(account('work'));
      return refused(409, 'label_in_use');
    };
    await open();
    const user = userEvent.setup();
    await openForm(user);
    await fill(user, 'work', madeUpKey());
    await user.click(addButton());
    expect(await within(form()).findByRole('alert')).toHaveTextContent(
      /^That name is taken\. Choose another\.$/,
    );
    expect(document.body).not.toHaveTextContent(/replace/i);
    // The list is read again, and shows the account that has it.
    expect(await screen.findByRole('listitem', { name: 'work' })).toBeInTheDocument();
  });

  it('with no connection nothing is sent, now or when it comes back', async () => {
    answers[`GET ${PATH}`] = () => Promise.reject(new TypeError('offline'));
    await open();
    const user = userEvent.setup();
    await openForm(user);
    await fill(user, 'work', madeUpKey());
    await user.click(addButton());
    expect(await within(form()).findByRole('alert')).toHaveTextContent(
      'The key was not saved. Mitzo cannot reach the gateway.',
    );
    delete answers[`GET ${PATH}`];
    act(() => {
      window.dispatchEvent(new Event('online'));
      FakeSource.latest().reconnect();
    });
    await new Promise((r) => setTimeout(r, 50));
    expect(posts()).toHaveLength(0);
  });

  it('a login that has ended goes to the sign-in screen', async () => {
    answers[`POST ${PATH}`] = () => json(401, { gateway: { code: 'login_expired' } });
    await open();
    const user = userEvent.setup();
    await openForm(user);
    await fill(user, 'work', madeUpKey());
    await user.click(addButton());
    await vi.waitFor(() => expect(window.location.pathname).toBe('/sign-in'));
  });
});

describe('an answer that is lost', () => {
  const lost: [string, () => Response | Promise<Response>][] = [
    ['store_unknown', () => json(503, { refused: { code: 'store_unknown' } })],
    ['outcome_unknown', () => json(503, { gateway: { code: 'outcome_unknown' } })],
    ['a dropped connection', () => Promise.reject(new TypeError('dropped'))],
    ['an answer that is not the gateway’s', () => new Response('<h1>502</h1>', { status: 502 })],
    ['a success that says nothing', () => json(200, {})],
    ['a refusal this version does not know', () => json(503, { refused: { code: 'new' } })],
  ];
  it.each(lost)('%s: the accounts are read before another try is offered', async (_, answer) => {
    answers[`POST ${PATH}`] = answer;
    await open();
    const user = userEvent.setup();
    await openForm(user);
    await fill(user, 'work', madeUpKey());
    // Each read of the accounts from now on, until one is of the custodian's own.
    let reading: (r: Response) => void = () => {};
    answers['GET /api/accounts'] = () => new Promise<Response>((r) => (reading = r));
    await user.click(addButton());
    const says = () => within(form()).getByRole('alert');
    await vi.waitFor(() => expect(says()).toHaveTextContent('The key may have been saved.'));
    const noTry = () => {
      expect(within(form()).queryByRole('button', { name: 'Add the key' })).toBeNull();
      expect(nameField()).toBeDisabled();
      expect(keyField()).toBeDisabled();
    };
    noTry();
    // A read that fails, or that is only the kernel's last view, settles nothing.
    for (const r of [
      () => json(503, { gateway: { code: 'kernel_unreachable' } }),
      () => json(200, { result: { accounts, refreshed: false } }),
    ]) {
      await act(async () => reading(r()));
      const check = await within(form()).findByRole('button', { name: 'Check the accounts again' });
      noTry();
      await user.click(check);
    }
    delete answers['GET /api/accounts'];
    await act(async () => reading(json(200, { result: { accounts, refreshed: true } })));
    await vi.waitFor(() => expect(says()).toHaveTextContent('probably not saved'));
    expect(says()).toHaveTextContent('changes nothing');
    expect(addButton()).toBeInTheDocument();
    expect(nameField()).toHaveValue('work');
    expect(posts()).toHaveLength(1);
  });

  it('says that it was saved when the account is there', async () => {
    answers[`POST ${PATH}`] = () => {
      accounts.push(account('work'));
      return Promise.reject(new TypeError('dropped'));
    };
    await open();
    const user = userEvent.setup();
    await openForm(user);
    await fill(user, 'work', madeUpKey());
    await user.click(addButton());
    expect(await within(form()).findByRole('status')).toHaveTextContent(
      'the key was saved: work is there',
    );
    expect(await screen.findByRole('listitem', { name: 'work' })).toBeInTheDocument();
    expect(posts()).toHaveLength(1);
  });
});

it('leaves the key in no store, storage, address, message, page or other request', async () => {
  await open();
  const user = userEvent.setup();
  await openForm(user);
  const keys: string[] = [];
  const outcomes: (() => Response | Promise<Response>)[] = [
    () => json(200, { result: { ready: true } }),
    () => json(409, { refused: { code: 'label_in_use' } }),
    () => json(400, { refused: { code: 'invalid', member: 'value' } }),
    () => Promise.reject(new TypeError('dropped')),
  ];
  for (const [i, answer] of outcomes.entries()) {
    answers[`POST ${PATH}`] = answer;
    keys.push(madeUpKey());
    await fill(user, `work-${i}`, keys[i]);
    await user.click(addButton());
    await vi.waitFor(() => expect(posts()).toHaveLength(i + 1));
    await vi.waitFor(() => expect(addButton()).toBeInTheDocument());
  }
  // One that is typed and not sent.
  keys.push(madeUpKey());
  await fill(user, 'work-4', keys[4]);

  const stores = [useAccounts, useKeyTries, useChat, useNeedsYou, useOpen, useSession];
  const others = calls.filter((c) => !posts().includes(c));
  const places: Record<string, string> = {
    stores: JSON.stringify(stores.map((s) => s.getState())),
    storage: JSON.stringify([{ ...localStorage }, { ...sessionStorage }]),
    address: `${window.location.href} ${JSON.stringify(window.history.state)}`,
    console: logged.map((l) => l.map((x) => `${String(x)} ${JSON.stringify(x)}`).join(' ')).join('\n'),
    page: document.documentElement.outerHTML,
    cookies: document.cookie,
    requests: JSON.stringify(others),
    addresses: posts().map((c) => c.url).join(),
  };
  expect(logged.length).toBeGreaterThan(0);
  for (const key of keys) {
    for (const [place, held] of Object.entries(places)) {
      for (let at = 'sk-ant-api03-'.length; at + 8 <= key.length; at++) {
        expect(held.includes(key.slice(at, at + 8)), place).toBe(false);
      }
    }
  }
  expect(posts().map((c) => JSON.parse(String(c.init?.body)).value)).toEqual(keys.slice(0, 4));
});

describe('a key added on another device', () => {
  const notice = () => screen.findByRole('alert', { name: 'Key added on another device' });

  it('is said on any screen as it happens, until the owner has seen it', async () => {
    await open('/');
    await vi.waitFor(() => expect(useKeyTries.getState().tries).toEqual([]));
    tries = [aTry(1)];
    act(() => FakeSource.latest().emit('accounts', '{}'));
    expect(await notice()).toHaveTextContent('API key added: workAnthropic API key, from laptop');
    expect(within(await notice()).getByRole('link', { name: 'Remove that device' })).toHaveAttribute(
      'href',
      '/devices',
    );
    await userEvent.click(within(await notice()).getByRole('button', { name: 'OK' }));
    await vi.waitFor(() =>
      expect(screen.queryByRole('alert', { name: 'Key added on another device' })).toBeNull(),
    );
    expect(tries[0].unseen).toBe(false);
  });

  it('is said when the app opens or comes back, for one it was not told of', async () => {
    tries = [aTry(2, { answer: 'no_answer', label: 'spare' }), aTry(1)];
    await open('/');
    expect(await notice()).toHaveTextContent('An API key may have been added: spare');
    expect(await notice()).toHaveTextContent('API key added: work');
    tries = [aTry(3, { label: 'third' }), ...tries];
    act(() => visibility('visible'));
    await vi.waitFor(async () => expect(await notice()).toHaveTextContent('third'));
  });

  it('stays when the gateway cannot note that it was seen', async () => {
    tries = [aTry(1)];
    answers['POST /api/accounts/key-tries/seen'] = () =>
      json(503, { gateway: { code: 'store_unavailable' } });
    await open('/');
    await userEvent.click(within(await notice()).getByRole('button', { name: 'OK' }));
    await vi.waitFor(() => expect(JSON.stringify(logged)).toContain('key_tries_seen'));
    expect(await notice()).toBeInTheDocument();
  });

  it('is not said of this device’s own, which the record shows with every other try', async () => {
    tries = [
      aTry(3, { this: true, device: 'iPhone', unseen: false }),
      aTry(2, { label: undefined, answer: 'invalid', unseen: false }),
      aTry(1, { answer: 'label_in_use', unseen: false }),
    ];
    await open();
    await userEvent.click(await screen.findByText('Keys added from a device'));
    const rows = within(screen.getByRole('table')).getAllByRole('row');
    expect(rows[0]).toHaveTextContent('iPhone (this device)');
    expect(rows[0]).toHaveTextContent('Added.');
    expect(rows[1]).toHaveTextContent('No valid name');
    expect(rows[2]).toHaveTextContent('Refused: the name was taken.');
    expect(screen.queryByRole('alert', { name: 'Key added on another device' })).toBeNull();
  });

  it('the accounts list is read again', async () => {
    await open();
    await screen.findByRole('listitem', { name: 'home' });
    accounts.push(account('work'));
    act(() => FakeSource.latest().emit('accounts', '{}'));
    expect(await screen.findByRole('listitem', { name: 'work' })).toBeInTheDocument();
  });
});
