// The phone's tab bar, More and Settings through the real app and stores, with
// only the gateway's HTTP answers and the device's storage played by the test.

import { act, cleanup, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { initAppearance, useAppearance } from '../appearance';
import { EMPTY_CHATS } from '../data/chat/model';
import { useChat } from '../data/chat/store';
import { CHAT_RESET, FakeOutbox, FakeSource } from '../data/chat/test-fixtures';
import type { NeedsYouItem } from '../data/gateway';
import { useNeedsYou } from '../data/needs-you/store';
import { unknownItem, viewOf } from '../data/needs-you/test-fixtures';
import { useSession } from '../data/store';

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });

let needsItems: NeedsYouItem[];
let signOutAnswer: () => Response;
/** Whether the device is in its light theme, and what hears it change. */
let light: boolean;
let themeChanged: () => void;

beforeAll(async () => {
  await Promise.all([import('./Chats'), import('./NeedsYou'), import('./More'), import('./Settings')]);
});

beforeEach(() => {
  needsItems = [];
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
      if (url === '/api/sessions') return json(200, { result: { cursor: 'start', sessions: [] } });
      if (url.startsWith('/api/needs-you')) return json(200, { needs_you: viewOf(needsItems) });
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
    ).toEqual(['Chats', 'Inbox', 'Work', 'More']);
    expect(current(nav)).toEqual(['Chats']);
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
