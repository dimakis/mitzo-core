// The phone's tab bar, Today, More and Settings through the real app and stores,
// with only the gateway's HTTP answers and the device's storage played by the test.

import { act, cleanup, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { initAppearance, useAppearance } from '../appearance';
import { EMPTY_CHATS } from '../data/chat/model';
import { useChat } from '../data/chat/store';
import { CHAT_RESET, FakeOutbox, FakeSource, wireView } from '../data/chat/test-fixtures';
import type { NeedsYouItem } from '../data/gateway';
import { useNeedsYou } from '../data/needs-you/store';
import { approvalItem, storageItem, unknownItem, viewOf } from '../data/needs-you/test-fixtures';
import { useSession } from '../data/store';

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });

let needsItems: NeedsYouItem[];
let needsFail: boolean;
let sessions: ReturnType<typeof wireView>[];
let signOutAnswer: () => Response;
/** Whether the device is in its light theme, and what hears it change. */
let light: boolean;
let themeChanged: () => void;

beforeAll(async () => {
  await Promise.all([import('./Today'), import('./Chats'), import('./NeedsYou'), import('./More'), import('./Settings')]);
});

beforeEach(() => {
  needsItems = [];
  needsFail = false;
  sessions = [];
  signOutAnswer = () => json(200, {});
  light = false;
  themeChanged = () => {};
  vi.stubGlobal('matchMedia', (query: string) => ({
    get matches() {
      return query.includes('light') && light;
    },
    addEventListener: (_: string, h: () => void) => {
      if (query.includes('light')) themeChanged = h;
    },
    removeEventListener: () => {},
  }));
  const outbox = new FakeOutbox();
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
      if (url === '/api/sessions') return json(200, { result: { cursor: 'start', sessions } });
      if (url.startsWith('/api/needs-you')) {
        return needsFail
          ? json(503, { gateway: { code: 'kernel_unreachable' } })
          : json(200, { needs_you: viewOf(needsItems) });
      }
      if (url === '/api/sign-out') return signOutAnswer();
      const routed = outbox.route(url, init);
      return routed ? json(routed.status, routed.body) : json(404, {});
    }),
  );
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  localStorage.clear();
  FakeSource.opened = [];
  useChat.setState({ ...EMPTY_CHATS, ...CHAT_RESET });
  useNeedsYou.setState({ view: null, failure: null });
  useSession.setState({ auth: { state: 'checking' }, kernel: null, signOutRefusal: null });
  window.history.pushState({}, '', '/');
});

const open = (path: string) => {
  window.history.pushState({}, '', path);
  render(<App />);
};
const tabs = () => screen.findByRole('navigation', { name: 'Main navigation' });
const current = (nav: HTMLElement) =>
  within(nav)
    .getAllByRole('link')
    .filter((a) => a.getAttribute('aria-current') === 'page')
    .map((a) => a.textContent);

describe('the tab bar', () => {
  it('has today’s places in today’s order, and marks the one shown', async () => {
    open('/');
    const nav = await tabs();
    expect(
      within(nav)
        .getAllByRole('link')
        .map((a) => a.textContent),
    ).toEqual(['Today', 'Chats', 'Inbox', 'Work', 'More']);
    expect(current(nav)).toEqual(['Today']);
    await userEvent.click(within(nav).getByRole('link', { name: 'Chats' }));
    await screen.findByRole('heading', { name: 'Chats' });
    expect(current(await tabs())).toEqual(['Chats']);
    await userEvent.click(within(nav).getByRole('link', { name: 'More' }));
    await userEvent.click(await screen.findByRole('link', { name: 'Settings' }));
    await screen.findByRole('heading', { name: 'Settings' });
    // A page opened from More is still More's.
    expect(current(await tabs())).toEqual(['More']);
  });

  it('counts what needs the owner on the Inbox, up to 99', async () => {
    needsItems = Array.from({ length: 100 }, (_, i) => unknownItem('2', `g2.${i + 1}`));
    open('/more');
    const inbox = await within(await tabs()).findByRole('link', { name: /^Inbox/ });
    expect(await within(inbox).findByLabelText('100 waiting')).toHaveTextContent('99+');
  });
});

describe('Today', () => {
  it('has the three open chats written in last, and leads to all of them and a new one', async () => {
    const chat = (id: string, name: string, at: number, over = {}) =>
      wireView(id, { name, name_source: 'first_input', last_input_at: at, ...over });
    sessions = [
      chat('1', 'Fourth', 1_000),
      chat('2', 'Third', 2_000),
      chat('3', 'First', 4_000, { turn: { turn: '1'.repeat(32), state: 'running' } }),
      chat('4', 'Second', 3_000),
      chat('5', 'Closed since', 9_000, { state: 'closed' }),
    ];
    open('/');
    const recent = await screen.findByRole('region', { name: 'Recent sessions' });
    await within(recent).findByText('First');
    const links = within(recent).getAllByRole('link');
    expect(links.map((a) => a.getAttribute('href'))).toEqual([
      '/chats',
      '/chats/3',
      '/chats/4',
      '/chats/2',
    ]);
    expect(links[1]).toHaveTextContent('Active · ');
    expect(links[2]).not.toHaveTextContent('Active');
    expect(screen.getByRole('link', { name: 'New session' })).toHaveAttribute('href', '/new');
  });

  it('says there are no chats only once the list has been read', async () => {
    open('/');
    const recent = await screen.findByRole('region', { name: 'Recent sessions' });
    expect(await within(recent).findByText('Your conversations will appear here.')).toBeVisible();
    expect(await screen.findByText('Nothing is waiting for you in any chat.')).toBeVisible();
  });

  it('opens what needs the owner in place, and an approval where its request is', async () => {
    sessions = [
      wireView('1', { name: 'List the files', name_source: 'first_input' }),
      wireView('4', { name: 'Nightly tidy', run: { service: 'maintenance' } }),
    ];
    needsItems = [approvalItem('1'), unknownItem('1', 'g1.2'), approvalItem('4')];
    open('/');
    const needs = await screen.findByRole('region', { name: 'Needs you' });
    const [approval, inRun] = await within(needs).findAllByRole('button', {
      name: /waiting for your approval/,
    });
    expect(approval).toHaveTextContent('List the files · Approval waiting');
    await userEvent.click(approval);
    const review = () => within(needs).getByRole('link', { name: 'Review request' });
    expect(review()).toHaveAttribute('href', '/chats/1?approval=g1.1');
    expect(within(needs).getByRole('button', { name: 'Reject' })).toBeEnabled();
    expect(inRun).toHaveTextContent('Nightly tidy');
    await userEvent.click(inRun);
    expect(review()).toHaveAttribute('href', '/pipelines/4?approval=g1.1');

    // One row is open at a time, with the Inbox's own command in it.
    await userEvent.click(within(needs).getByRole('button', { name: /took effect/ }));
    expect(approval).toHaveAttribute('aria-expanded', 'false');
    expect(within(needs).getByRole('button', { name: 'Acknowledge' })).toBeEnabled();
  });

  it('shows five of what needs the owner, and the rest when asked', async () => {
    needsItems = [storageItem(), ...Array.from({ length: 6 }, (_, i) => unknownItem('2', `g2.${i}`))];
    open('/');
    const needs = await screen.findByRole('region', { name: 'Needs you' });
    const more = await within(needs).findByRole('button', { name: 'Show 2 more' });
    expect(within(needs).getAllByRole('listitem')).toHaveLength(5);
    await userEvent.click(more);
    expect(within(needs).getAllByRole('listitem')).toHaveLength(7);
  });

  it('never says nothing waits when that could not be checked', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    needsFail = true;
    open('/');
    const needs = await screen.findByRole('region', { name: 'Needs you' });
    expect(await within(needs).findByRole('alert')).toHaveTextContent('Couldn’t check the gateway');
    expect(within(needs).queryByText(/Nothing is waiting/)).toBeNull();
  });
});

describe('More', () => {
  it('opens each place that has no tab, and says who is signed in', async () => {
    open('/more');
    const workspace = await screen.findByRole('region', { name: 'Workspace' });
    const preferences = screen.getByRole('region', { name: 'Preferences' });
    const places = (group: HTMLElement) =>
      within(group)
        .getAllByRole('link')
        .map((a) => [a.textContent, a.getAttribute('href')]);
    expect(places(workspace)).toEqual([
      ['Pipelines', '/pipelines'],
      ['Accounts and usage', '/accounts'],
    ]);
    expect(places(preferences)).toEqual([
      ['Settings', '/settings'],
      ['Devices', '/devices'],
    ]);
    expect(screen.getByText(/^Signed in as iPhone until /)).toBeInTheDocument();
  });

  it('signs out, and says why when that did not happen', async () => {
    signOutAnswer = () => json(503, { refusal: { code: 'store_unavailable' } });
    open('/more');
    await userEvent.click(await screen.findByRole('button', { name: 'Sign out' }));
    expect(await screen.findByRole('alert')).not.toBeEmptyDOMElement();
    expect(screen.getByRole('heading', { name: 'More' })).toBeInTheDocument();

    signOutAnswer = () => json(200, {});
    await userEvent.click(screen.getByRole('button', { name: 'Sign out' }));
    await vi.waitFor(() => expect(window.location.pathname).toBe('/sign-in'));
  });
});

describe('Appearance', () => {
  const page = document.documentElement;

  it('applies each choice at once, keeps it on this device, and resets', async () => {
    initAppearance();
    open('/settings');
    await userEvent.selectOptions(await screen.findByLabelText('Theme'), 'Dark');
    await userEvent.click(screen.getByRole('radio', { name: 'Mint' }));
    await userEvent.selectOptions(screen.getByLabelText('Font'), 'Georgia');
    expect({ ...page.dataset }).toMatchObject({ theme: 'dark', accent: 'mint', font: 'georgia' });

    // The next visit starts in the same look.
    useAppearance.setState({ theme: 'system', accent: 'lavender', font: 'system' });
    page.dataset.accent = 'lavender';
    act(() => initAppearance());
    expect({ ...page.dataset }).toMatchObject({ theme: 'dark', accent: 'mint', font: 'georgia' });
    expect(screen.getByRole('radio', { name: 'Mint' })).toBeChecked();

    await userEvent.click(screen.getByRole('button', { name: 'Reset appearance' }));
    expect({ ...page.dataset }).toMatchObject({ accent: 'lavender', font: 'system' });
    expect(screen.getByLabelText('Theme')).toHaveValue('system');
  });

  it('a kept value this client does not have is the default', () => {
    localStorage.setItem('mitzo-accent', 'tartan');
    localStorage.setItem('mitzo-font', 'verdana');
    initAppearance();
    expect({ ...page.dataset }).toMatchObject({ accent: 'lavender', font: 'verdana' });
  });

  it('the system theme follows the device, and a chosen one does not', () => {
    light = true;
    initAppearance();
    expect(page.dataset.theme).toBe('light');
    light = false;
    themeChanged();
    expect(page.dataset.theme).toBe('dark');
    useAppearance.getState().change({ theme: 'light' });
    themeChanged();
    expect(page.dataset.theme).toBe('light');
  });

  it('says so when the device cannot keep the change, and still applies it', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    vi.stubGlobal('localStorage', {
      getItem: () => null,
      setItem: () => {
        throw new DOMException('refused', 'SecurityError');
      },
      clear: () => {},
    });
    initAppearance();
    open('/settings');
    await userEvent.click(await screen.findByRole('radio', { name: 'Coral' }));
    expect(page.dataset.accent).toBe('coral');
    expect(screen.getByRole('status')).toHaveTextContent('These changes last until you close Mitzo');
    expect(warn).toHaveBeenCalledWith(
      '[mitzo] appearance unavailable',
      expect.objectContaining({ stage: 'appearance_write', name: 'SecurityError' }),
    );
  });
});
