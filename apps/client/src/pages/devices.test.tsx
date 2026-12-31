// The Devices screen through the real app, store and gateway client, with
// only the gateway's HTTP answers played by the test (MVP 1 line 1.6).

import { act, cleanup, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { EMPTY_CHATS } from '../data/chat/model';
import { useChat } from '../data/chat/store';
import { CHAT_RESET, FakeOutbox, FakeSource } from '../data/chat/test-fixtures';
import { useDevices } from '../data/devices/store';
import { useNeedsYou } from '../data/needs-you/store';
import { useSession } from '../data/store';

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });

const HOUR = 3_600_000;
const EXPIRES = 1_900_000_000_000;

interface Row {
  id: number;
  device: string;
  expires_at: number;
  state: 'live' | 'expired';
  push: boolean;
  this: boolean;
}

let rows: Row[];
let posts: { url: string; body: unknown }[];
/** What the gateway answers a POST, by path; admitted by default. */
let answers: Record<string, () => Response>;
let outbox: FakeOutbox;
/** How the gateway answers `GET /api/devices`; the current rows by default. */
let devicesAnswer: (() => Promise<Response>) | null;

beforeEach(() => {
  devicesAnswer = null;
  rows = [
    { id: 1, device: 'iPhone', expires_at: EXPIRES, state: 'live', push: true, this: true },
    { id: 2, device: 'Laptop', expires_at: EXPIRES - HOUR, state: 'live', push: false, this: false },
    { id: 3, device: 'Old iPad', expires_at: 1_000, state: 'expired', push: false, this: false },
  ];
  posts = [];
  answers = {};
  outbox = new FakeOutbox();
  vi.stubGlobal('EventSource', FakeSource);
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      if (url === '/api/me') {
        return json(200, {
          device: 'iPhone',
          expires_at: EXPIRES,
          kernel: { state: 'connected', owner: 'o1', generation: 3 },
        });
      }
      if (url === '/api/sessions') return json(200, { result: { cursor: 'start', sessions: [] } });
      if (url.startsWith('/api/needs-you')) {
        return json(200, { needs_you: { sources: [], items: [] } });
      }
      if (url === '/api/devices') {
        return devicesAnswer ? devicesAnswer() : json(200, { devices: rows });
      }
      if (url.startsWith('/api/devices/')) {
        const body = JSON.parse(String(init?.body)) as Record<string, unknown>;
        posts.push({ url, body });
        const answer = answers[url];
        if (answer) return answer();
        if (url === '/api/devices/remove') {
          rows = rows.filter((r) => r.id !== body.id);
          return json(200, {});
        }
        rows = rows.map((r) => (r.this ? { ...r, expires_at: EXPIRES + 24 * HOUR } : r));
        return json(200, { device: 'iPhone', expires_at: EXPIRES + 24 * HOUR });
      }
      const routed = outbox.route(url, init);
      if (routed) return json(routed.status, routed.body);
      return json(404, {});
    }),
  );
});

beforeAll(async () => {
  await Promise.all([import('./Devices'), import('./More')]);
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  FakeSource.opened = [];
  useChat.setState({ ...EMPTY_CHATS, ...CHAT_RESET });
  useDevices.getState().reset();
  useNeedsYou.setState({ view: null, failure: null });
  useSession.setState({ auth: { state: 'checking' }, kernel: null });
  window.history.pushState({}, '', '/');
});

async function openDevices() {
  window.history.pushState({}, '', '/devices');
  render(<App />);
  return screen.findByRole('list');
}

const item = (name: string) => screen.getByRole('listitem', { name });

describe('the devices screen', () => {
  it('lists every device, this one marked, with its login and notifications', async () => {
    await openDevices();
    expect(within(item('iPhone')).getByText('This device')).toBeInTheDocument();
    expect(item('iPhone')).toHaveTextContent('Notifications on');
    expect(item('Laptop')).toHaveTextContent('Signed in until');
    expect(item('Laptop')).not.toHaveTextContent('This device');
    expect(item('Old iPad')).toHaveTextContent('Expired');
    // This device is renewed, not removed; signing it out is under More.
    expect(within(item('iPhone')).queryByRole('button', { name: 'Remove' })).toBeNull();
  });

  it('is reached from More', async () => {
    render(<App />);
    await userEvent.click(await screen.findByRole('link', { name: 'More' }));
    await userEvent.click(await screen.findByRole('link', { name: 'Devices' }));
    expect(await screen.findByRole('heading', { name: 'Devices' })).toBeInTheDocument();
  });

  it('removes another device only after the owner confirms, then reads the list again', async () => {
    await openDevices();
    await userEvent.click(within(item('Laptop')).getByRole('button', { name: 'Remove' }));
    expect(posts).toHaveLength(0);
    const confirm = within(item('Laptop')).getByRole('group', { name: 'Remove Laptop' });
    expect(confirm).toHaveTextContent('Its agents keep running.');
    await userEvent.click(within(confirm).getByRole('button', { name: 'Keep it' }));
    expect(posts).toHaveLength(0);

    await userEvent.click(within(item('Laptop')).getByRole('button', { name: 'Remove' }));
    await userEvent.click(within(item('Laptop')).getByRole('button', { name: 'Remove it' }));
    await vi.waitFor(() => expect(screen.queryByRole('listitem', { name: 'Laptop' })).toBeNull());
    expect(posts).toEqual([{ url: '/api/devices/remove', body: { id: 2 } }]);
    expect(item('iPhone')).toBeInTheDocument();
  });

  it('shows a refused removal in words, and keeps the device listed', async () => {
    answers['/api/devices/remove'] = () => json(503, { gateway: { code: 'store_unavailable' } });
    await openDevices();
    await userEvent.click(within(item('Laptop')).getByRole('button', { name: 'Remove' }));
    await userEvent.click(within(item('Laptop')).getByRole('button', { name: 'Remove it' }));
    expect(await within(item('Laptop')).findByRole('alert')).toHaveTextContent('Not removed:');
  });

  it('renews this device’s login with the passphrase', async () => {
    await openDevices();
    const form = within(item('iPhone')).getByRole('form', { name: 'Renew this device’s login' });
    const renew = within(form).getByRole('button', { name: 'Renew this login' });
    expect(renew).toBeDisabled();
    await userEvent.type(within(form).getByLabelText('Passphrase'), 'correct horse');
    await userEvent.click(renew);
    expect(await within(form).findByRole('status')).toHaveTextContent('Renewed until');
    expect(posts).toEqual([{ url: '/api/devices/renew', body: { passphrase: 'correct horse' } }]);
    // The session knows the login's new expiry, and the field is cleared.
    const auth = useSession.getState().auth;
    expect(auth.state === 'signed_in' && auth.expiresAt).toBe(EXPIRES + 24 * HOUR);
    expect(within(form).getByLabelText('Passphrase')).toHaveValue('');
  });

  it('a wrong passphrase renews nothing and says so', async () => {
    answers['/api/devices/renew'] = () => json(401, { gateway: { code: 'sign_in_refused' } });
    await openDevices();
    const form = within(item('iPhone')).getByRole('form', { name: 'Renew this device’s login' });
    await userEvent.type(within(form).getByLabelText('Passphrase'), 'wrong');
    await userEvent.click(within(form).getByRole('button', { name: 'Renew this login' }));
    expect(await within(form).findByRole('alert')).toHaveTextContent('Not renewed:');
    const auth = useSession.getState().auth;
    expect(auth.state === 'signed_in' && auth.expiresAt).toBe(EXPIRES);
  });

  it.each([
    ['a read', 'login_expired'],
    ['a removal', 'not_signed_in'],
    ['a renewal', 'login_expired'],
  ])('%s refused with %s ends this device’s session', async (what, code) => {
    const gone = () => json(401, { gateway: { code } });
    if (what === 'a read') devicesAnswer = async () => gone();
    if (what === 'a removal') answers['/api/devices/remove'] = gone;
    if (what === 'a renewal') answers['/api/devices/renew'] = gone;
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    window.history.pushState({}, '', '/devices');
    render(<App />);
    if (what === 'a removal') {
      await screen.findByRole('list');
      await userEvent.click(within(item('Laptop')).getByRole('button', { name: 'Remove' }));
      await userEvent.click(within(item('Laptop')).getByRole('button', { name: 'Remove it' }));
    }
    if (what === 'a renewal') {
      await screen.findByRole('list');
      const form = within(item('iPhone')).getByRole('form', { name: 'Renew this device’s login' });
      await userEvent.type(within(form).getByLabelText('Passphrase'), 'correct horse');
      await userEvent.click(within(form).getByRole('button', { name: 'Renew this login' }));
    }
    await vi.waitFor(() => expect(useSession.getState().auth.state).toBe('signed_out'));
    expect(console.warn).toHaveBeenCalledWith(
      '[mitzo] devices request refused',
      expect.objectContaining({ code }),
    );
  });

  it('an answer that does not fit is refused, never rendered', async () => {
    devicesAnswer = async () => json(200, { devices: [{ id: 'one', device: 'iPhone' }] });
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    window.history.pushState({}, '', '/devices');
    render(<App />);
    expect(await screen.findByRole('alert')).toHaveTextContent('Couldn’t read the devices.');
    expect(screen.queryByRole('list')).toBeNull();
    expect(console.warn).toHaveBeenCalledWith(
      '[mitzo] devices request refused',
      expect.objectContaining({ stage: 'devices_read', code: 'unexpected_answer' }),
    );
  });

  it('a later visit shows nothing of the last one until its own read answers', async () => {
    answers['/api/devices/renew'] = () => json(401, { gateway: { code: 'sign_in_refused' } });
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    await openDevices();
    const form = within(item('iPhone')).getByRole('form', { name: 'Renew this device’s login' });
    await userEvent.type(within(form).getByLabelText('Passphrase'), 'wrong');
    await userEvent.click(within(form).getByRole('button', { name: 'Renew this login' }));
    await within(form).findByRole('alert');
    await userEvent.click(screen.getByRole('link', { name: 'More' }));

    // The next read does not answer yet: the screen says it is reading.
    let answer: (r: Response) => void = () => {};
    devicesAnswer = () => new Promise((resolve) => (answer = resolve));
    await userEvent.click(await screen.findByRole('link', { name: 'Devices' }));
    expect(await screen.findByText('Reading the devices…')).toBeInTheDocument();
    expect(screen.queryByRole('list')).toBeNull();
    expect(screen.queryByText(/Not renewed/)).toBeNull();
    await act(async () => answer(json(200, { devices: rows })));
    expect(await screen.findByRole('list')).toBeInTheDocument();
    expect(screen.queryByText(/Not renewed/)).toBeNull();
  });

  it('a slow read never brings back a device a later read removed', async () => {
    // The first read answers only after the removal's own read has.
    let first: (r: Response) => void = () => {};
    let calls = 0;
    devicesAnswer = () => {
      calls += 1;
      return calls === 1
        ? new Promise((resolve) => (first = resolve))
        : Promise.resolve(json(200, { devices: rows }));
    };
    window.history.pushState({}, '', '/devices');
    render(<App />);
    await vi.waitFor(() => expect(calls).toBe(1));
    const before = rows;
    await act(() => useDevices.getState().remove(2));
    expect(await screen.findByRole('listitem', { name: 'Old iPad' })).toBeInTheDocument();
    expect(screen.queryByRole('listitem', { name: 'Laptop' })).toBeNull();
    await act(async () => first(json(200, { devices: before })));
    expect(screen.queryByRole('listitem', { name: 'Laptop' })).toBeNull();
  });

  it('a list that cannot be read says so, never an empty list', async () => {
    vi.mocked(fetch).mockImplementation(async (url) => {
      if (url === '/api/me') {
        return json(200, {
          device: 'iPhone',
          expires_at: EXPIRES,
          kernel: { state: 'connected', owner: 'o1', generation: 3 },
        });
      }
      if (url === '/api/devices') return json(503, { gateway: { code: 'store_unavailable' } });
      return json(404, {});
    });
    window.history.pushState({}, '', '/devices');
    render(<App />);
    expect(await screen.findByRole('alert')).toHaveTextContent('Couldn’t read the devices.');
    expect(screen.queryByRole('list')).toBeNull();
    await act(async () => {});
  });
});
