// The desktop layout end to end through the client: the real app and stores,
// with only the gateway's answers, its event stream and the window's width
// played by the test.

import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { EMPTY_CHATS } from '../data/chat/model';
import { useChat } from '../data/chat/store';
import { CHAT_RESET, FakeOutbox, FakeSource, wireView } from '../data/chat/test-fixtures';
import type { NeedsYouItem } from '../data/gateway';
import { useNeedsYou } from '../data/needs-you/store';
import { unknownItem, viewOf } from '../data/needs-you/test-fixtures';
import { useSession } from '../data/store';

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });

/** The window's width, and a way to change it. */
let resizeTo: (px: number) => void;
let needsItems: NeedsYouItem[];

beforeAll(async () => {
  // Load the lazily loaded parts once, so no test waits on their first transform.
  await Promise.all([
    import('./Chat'),
    import('./Chats'),
    import('./Work'),
    import('./NewChat'),
    import('./Pipelines'),
    import('../components/desktop/DesktopSide'),
  ]);
});

beforeEach(() => {
  needsItems = [];
  const heard = new Set<() => void>();
  resizeTo = (px) => {
    vi.stubGlobal('innerWidth', px);
    act(() => {
      heard.forEach((h) => h());
      window.dispatchEvent(new Event('resize'));
    });
  };
  vi.stubGlobal('innerWidth', 1280);
  vi.stubGlobal('matchMedia', (query: string) => ({
    get matches() {
      const min = /min-width: (\d+)px/.exec(query);
      return min !== null && window.innerWidth >= Number(min[1]);
    },
    addEventListener: (_: string, h: () => void) => heard.add(h),
    removeEventListener: (_: string, h: () => void) => heard.delete(h),
  }));
  vi.stubGlobal('EventSource', FakeSource);
  const views = [
    wireView('1', { name: 'List the files', name_source: 'first_input' }),
    wireView('2', { name: 'Other chat', name_source: 'first_input' }),
    wireView('3', { name: 'Old chat', name_source: 'first_input', state: 'closed' }),
  ];
  const outbox = new FakeOutbox();
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      if (url === '/api/me') {
        return json(200, {
          device: 'Mac',
          expires_at: 1_900_000_000_000,
          kernel: { state: 'connected', owner: 'o1', generation: 3 },
        });
      }
      if (url === '/api/sessions') {
        return json(200, { result: { cursor: 'start', sessions: views } });
      }
      if (url.endsWith('/turns')) return json(200, { cursor: 'start', turns: [] });
      const one = views.find((v) => url === `/api/sessions/${v.session}`);
      if (one) return json(200, { result: { cursor: 'start', session: one } });
      if (url.startsWith('/api/needs-you')) return json(200, { needs_you: viewOf(needsItems) });
      const routed = outbox.route(url, init);
      return routed ? json(routed.status, routed.body) : json(404, {});
    }),
  );
});

afterEach(() => {
  // Unmount first: a mounted app would check the login again when the store resets.
  cleanup();
  localStorage.clear();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  FakeSource.opened = [];
  useChat.setState({ ...EMPTY_CHATS, ...CHAT_RESET });
  useSession.setState({ auth: { state: 'checking' }, kernel: null });
  useNeedsYou.setState({ view: null, failure: null });
  window.history.pushState({}, '', '/');
});

const open = (path: string) => {
  window.history.pushState({}, '', path);
  render(<App />);
};
const nav = () => screen.findByRole('navigation', { name: 'Main navigation' });
const list = () => screen.findByRole('region', { name: 'Conversations' });
const current = (el: HTMLElement) =>
  within(el)
    .getAllByRole('link')
    .filter((a) => a.getAttribute('aria-current') === 'page')
    .map((a) => a.textContent);

describe('in a wide window', () => {
  it('a chat has the navigation and the other chats beside it, and opens one from there', async () => {
    open('/chats/1');
    expect(current(await nav())).toEqual(['Chats']);
    const chats = await list();
    await within(chats).findByText('Other chat');
    expect(current(chats)[0]).toContain('List the files');
    // Closed chats wait behind their button, as on the list's own page.
    expect(within(chats).queryByText('Old chat')).toBeNull();
    await userEvent.click(within(chats).getByRole('button', { name: 'Show closed (1)' }));
    expect(within(chats).getByText('Old chat')).toBeInTheDocument();

    await userEvent.click(within(chats).getByText('Other chat'));
    expect(window.location.pathname).toBe('/chats/2');
    expect(current(chats)[0]).toContain('Other chat');
    expect(screen.getByText('Other chat', { selector: 'strong' })).toBeInTheDocument();
  });

  it('a new chat has the chats beside it, and any other screen has the navigation only', async () => {
    open('/new');
    await list();
    await userEvent.click(within(await nav()).getByRole('link', { name: 'Work' }));
    expect(window.location.pathname).toBe('/work');
    expect(current(await nav())).toEqual(['Work']);
    expect(screen.queryByRole('region', { name: 'Conversations' })).toBeNull();
    await userEvent.click(within(await nav()).getByRole('link', { name: 'Pipelines' }));
    expect(window.location.pathname).toBe('/pipelines');
    expect(current(await nav())).toEqual(['Pipelines']);
  });

  it('the navigation counts what needs the owner', async () => {
    needsItems = [unknownItem('2', 'g2.1')];
    open('/chats/1');
    expect(await within(await nav()).findByLabelText('1 waiting')).toBeInTheDocument();
  });

  it('a folded panel stays folded when the app is opened again', async () => {
    open('/chats/1');
    await list();
    await userEvent.click(screen.getByRole('button', { name: 'Hide conversations' }));
    await userEvent.click(screen.getByRole('button', { name: 'Collapse navigation' }));
    expect(screen.queryByRole('region', { name: 'Conversations' })).toBeNull();
    // Folded, its links keep their names.
    expect(within(await nav()).getByRole('link', { name: 'Work' })).toBeInTheDocument();
    cleanup();
    open('/chats/1');
    expect(await screen.findByRole('button', { name: 'Show conversations' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Expand navigation' })).toBeInTheDocument();
  });

  it('a panel is resized with the keys or by dragging, and a double click puts it back', async () => {
    open('/chats/1');
    const divider = await screen.findByRole('separator', { name: 'Resize conversations' });
    const width = () => Number(divider.getAttribute('aria-valuenow'));
    expect(width()).toBe(280);
    divider.focus();
    await userEvent.keyboard('{ArrowRight}{ArrowRight}{ArrowLeft}');
    expect(width()).toBe(290);
    fireEvent.pointerDown(divider, { button: 0, pointerId: 1, clientX: 400 });
    fireEvent.pointerMove(divider, { pointerId: 1, clientX: 450 });
    fireEvent.pointerUp(divider, { pointerId: 1 });
    fireEvent.pointerMove(divider, { pointerId: 1, clientX: 900 });
    expect(width()).toBe(340);
    await userEvent.keyboard('{Home}');
    expect(width()).toBe(160);
    fireEvent.doubleClick(divider);
    expect(width()).toBe(280);
  });

  it('kept widths that are not widths are the defaults, and the next change is kept', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    localStorage.setItem('mitzo-desktop-panel-widths', '{"navigation":"wide"}');
    open('/chats/1');
    const divider = await screen.findByRole('separator', { name: 'Resize conversations' });
    expect(divider).toHaveAttribute('aria-valuenow', '280');
    // The device's storage works: only what it held was wrong.
    expect(screen.queryByText(/browser storage is unavailable/)).toBeNull();
    expect(console.warn).toHaveBeenCalledWith(
      '[mitzo] layout preference invalid',
      expect.objectContaining({ stage: 'layout_preference_decode' }),
    );
    divider.focus();
    await userEvent.keyboard('{Home}');
    cleanup();
    open('/chats/1');
    expect(
      await screen.findByRole('separator', { name: 'Resize conversations' }),
    ).toHaveAttribute('aria-valuenow', '160');
  });

  it('a layout that cannot be read says so, and has the defaults', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => {
      throw new DOMException('denied', 'SecurityError');
    });
    open('/chats/1');
    expect(
      await screen.findByRole('separator', { name: 'Resize conversations' }),
    ).toHaveAttribute('aria-valuenow', '280');
    expect(screen.getByText(/browser storage is unavailable/)).toBeInTheDocument();
    expect(console.warn).toHaveBeenCalledWith(
      '[mitzo] layout preference unavailable',
      expect.objectContaining({ stage: 'layout_preference_read', name: 'SecurityError' }),
    );
  });

  it('a layout that cannot be kept still applies, and says so', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new DOMException('full', 'QuotaExceededError');
    });
    open('/chats/1');
    await list();
    await userEvent.click(screen.getByRole('button', { name: 'Hide conversations' }));
    expect(screen.queryByRole('region', { name: 'Conversations' })).toBeNull();
    expect(screen.getByText(/browser storage is unavailable/)).toBeInTheDocument();
    expect(console.warn).toHaveBeenCalledWith(
      '[mitzo] layout preference unavailable',
      expect.objectContaining({ stage: 'layout_preference_write', name: 'QuotaExceededError' }),
    );
  });
});

describe('when the window’s width changes', () => {
  it('the screen shown stays mounted, and the panels come and go beside it', async () => {
    resizeTo(390);
    open('/chats/1');
    const field = await screen.findByLabelText('Message Mitzo');
    // The phone's tab bar, and none of the panels.
    expect(await nav()).toHaveClass('workspace-tabs');
    expect(screen.queryByRole('region', { name: 'Conversations' })).toBeNull();
    await userEvent.type(field, 'Half a message');
    resizeTo(1280);
    await list();
    expect(await nav()).toHaveClass('workspace-nav');
    expect(screen.getByLabelText('Message Mitzo')).toBe(field);
    expect(field).toHaveValue('Half a message');
    resizeTo(390);
    expect(screen.queryByRole('region', { name: 'Conversations' })).toBeNull();
    expect(screen.getByLabelText('Message Mitzo')).toBe(field);
  });
});
