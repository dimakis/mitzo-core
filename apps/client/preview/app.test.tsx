// The client over the preview's gateway: every page opens with made-up data
// and no request goes unanswered, and what the owner does changes the state.

import { cleanup, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { NeedsYouItem } from '../src/data/gateway';
import { STATES, stateById } from './data/states';
import { createPreviewGateway, REPLY } from './gateway';

// A cold run loads the whole client once for each page.
vi.setConfig({ testTimeout: 30_000 });

/** What the preview said it could not do. */
let said: string[];

beforeEach(() => {
  said = [];
  // Every store starts anew, as in a page that was just opened.
  vi.resetModules();
  vi.stubGlobal('matchMedia', () => ({
    matches: false,
    addEventListener: () => {},
    removeEventListener: () => {},
  }));
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  localStorage.clear();
  window.history.pushState({}, '', '/');
});

const gatewayOf = (state: string) =>
  createPreviewGateway({ state: stateById(state), tell: (t) => said.push(t), pace: 0 });

async function open(path?: string, state = 'everyday') {
  const gateway = gatewayOf(state);
  vi.stubGlobal('fetch', gateway.fetch);
  vi.stubGlobal('EventSource', gateway.EventSource);
  window.history.pushState({}, '', path ?? gateway.path);
  const { App } = await import('../src/App');
  render(<App />);
}

const SLOW = { timeout: 10_000 };
const approval = () => screen.findByRole('region', { name: 'Approval required' }, SLOW);
const tab = async (name: RegExp) => {
  const nav = await screen.findByRole('navigation', { name: 'Main navigation' }, SLOW);
  await userEvent.click(within(nav).getByRole('link', { name }));
};

describe('every page of the client', () => {
  it.each([
    ['/', 'Speed up the importer'],
    ['/chats', 'Plan the vegetable garden'],
    ['/chats/1', 'Almost all the time goes into saving'],
    ['/chats/2', 'Write me a shopping list.'],
    ['/needs-you', 'Weekly backup check'],
    ['/new', /^work-key · .+ · Agent$/],
    ['/work', 'Importing a big folder takes seconds, not minutes'],
    ['/work/outcome-1-feature-1-slice-2', 'Plan: the import index'],
    ['/pipelines', 'Nightly tidy'],
    ['/pipelines/6', /backup can be restored/],
    ['/devices', 'MacBook'],
    ['/accounts', 'work-key'],
    ['/more', 'Accounts and usage'],
    ['/settings', 'Georgia'],
  ])('%s shows its made-up data, and asks for nothing the preview lacks', async (path, shown) => {
    await open(path);
    expect((await screen.findAllByText(shown, { exact: false }, SLOW)).length).toBeGreaterThan(0);
    expect(said).toEqual([]);
  });
});

describe('every example state', () => {
  it.each(STATES.map((s) => [s.label, s.id]))('%s opens', async (_label, id) => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    await open(undefined, id);
    const shown = {
      everyday: 'Speed up the importer',
      empty: 'Your conversations will appear here.',
      inbox: 'Storage nearly full',
      'new-chat': /with your knowledge, 5e1f7ab/,
      'no-knowledge': /It can’t start with your knowledge/,
      'told-changed': /with your knowledge, 5e1f7ab/,
      unreachable: /cannot reach the kernel/,
      'key-added': /API key added/,
      'signed-out': 'Sign in',
    }[id];
    if (!shown) throw new Error(`say here what shows that the state ${id} opened`);
    expect((await screen.findAllByText(shown, { exact: false }, SLOW)).length).toBeGreaterThan(0);
    expect(said).toEqual([]);
  });
});

describe('what the owner does', () => {
  it('an approved request runs, and leaves the Inbox', async () => {
    await open('/chats/1');
    await userEvent.click(within(await approval()).getByRole('button', { name: 'Approve' }));
    expect(await screen.findByText(/The index is in place/, undefined, SLOW)).toBeInTheDocument();
    expect(screen.queryByRole('region', { name: 'Approval required' })).toBeNull();
    await tab(/^Inbox/);
    await screen.findByText(/Weekly backup check/, undefined, SLOW);
    expect(screen.queryByText(/Speed up the importer/)).toBeNull();
    expect(said).toEqual([]);
  });

  it('a new chat opens, and answers its first message', async () => {
    await open('/new');
    const box = await screen.findByRole('textbox', { name: /message/i }, SLOW);
    await userEvent.type(box, 'What can you do?');
    // The first message opens the chat: there is nothing to press before it.
    const start = screen.getByRole('button', { name: 'Start session' });
    await waitFor(() => expect(start).toBeEnabled(), SLOW);
    await userEvent.click(start);
    expect(await screen.findByText(/no agent runs in the preview/, undefined, SLOW)).toBeInTheDocument();
    // In the chat it opened, with the message there once, and ready for the next.
    expect(window.location.pathname).toMatch(/^\/chats\/\d+$/);
    expect(await screen.findByRole('button', { name: 'Send message' }, SLOW)).toBeInTheDocument();
    await waitFor(() =>
      expect(screen.getAllByText('What can you do?', { selector: '.chat-messages *' })).toHaveLength(1),
    );
    await tab(/^Chats/);
    expect(await screen.findByText('What can you do?', undefined, SLOW)).toBeInTheDocument();
    expect(said).toEqual([]);
  });

  const begin = async () => {
    await userEvent.type(await screen.findByRole('textbox', { name: /message/i }, SLOW), 'Hello');
    const start = screen.getByRole('button', { name: 'Start session' });
    await waitFor(() => expect(start).toBeEnabled(), SLOW);
    await userEvent.click(start);
  };
  const knowledge = async () => {
    await userEvent.click(await screen.findByRole('button', { name: 'Chat settings' }, SLOW));
    const settings = await screen.findByRole('region', { name: 'Chat settings' });
    return within(settings).findByText(/This chat started with|Not recorded/, undefined, SLOW);
  };

  it('a new chat names the knowledge it started with', async () => {
    await open('/new');
    await begin();
    expect(await screen.findByText(/no agent runs in the preview/, undefined, SLOW)).toBeVisible();
    expect(await knowledge()).toHaveTextContent(`revision ${'5e1f7ab2'.repeat(5)}.`);
    expect(said).toEqual([]);
  });

  it('a new chat starts without knowledge once the owner says so', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    await open(undefined, 'no-knowledge');
    await userEvent.click(await screen.findByRole('button', { name: 'Start without it' }, SLOW));
    await begin();
    expect(await screen.findByText(/no agent runs in the preview/, undefined, SLOW)).toBeVisible();
    expect(await knowledge()).toHaveTextContent('This chat started without your knowledge.');
    expect(said).toEqual([]);
  });

  it('a new chat whose text arrives changed does not open', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    await open(undefined, 'told-changed');
    await begin();
    expect(await screen.findByText(/changed on its way from the Mac/, undefined, SLOW)).toBeVisible();
    expect(window.location.pathname).toBe('/new');
    expect(said).toEqual([]);
  });

  it.each([
    ['1', `revision ${'c40d93e6'.repeat(5)}.`],
    ['2', 'without your knowledge'],
    ['3', 'Not recorded'],
  ])('chat %s says what it started with', async (chat, says) => {
    await open(`/chats/${chat}`);
    expect(await knowledge()).toHaveTextContent(says);
    expect(said).toEqual([]);
  });

  it('a work item’s document opens', async () => {
    await open('/work/outcome-1-feature-1-slice-2');
    await userEvent.click(await screen.findByText('Plan: the import index', undefined, SLOW));
    expect(await screen.findByText(/reads the whole table/, undefined, SLOW)).toBeInTheDocument();
    expect(said).toEqual([]);
  });
});

describe('the gateway', () => {
  const ask = async (g: ReturnType<typeof gatewayOf>, path: string, body?: unknown) => {
    const r = await g.fetch(path, body === undefined ? {} : { method: 'POST', body: JSON.stringify(body) });
    return { status: r.status, body: await r.json() };
  };
  const inbox = async (g: ReturnType<typeof gatewayOf>): Promise<NeedsYouItem[]> =>
    (await ask(g, '/api/needs-you?after=c1.1.0')).body.needs_you.items;

  it('settles every kind of Inbox item with every command it offers', async () => {
    const offered = (await inbox(gatewayOf('inbox'))).flatMap((i) =>
      i.resolve.flatMap((r) => (r.by === 'command' ? [{ id: i.id, r }] : [])),
    );
    expect(new Set(offered.map((o) => o.r.command.method)).size).toBeGreaterThan(7);
    for (const { id, r } of offered) {
      const g = gatewayOf('inbox');
      const needs = { value: 900, account: 'work-key' };
      const given = Object.fromEntries((r.needs ?? []).map((n) => [n, needs[n as keyof typeof needs]]));
      const a = await ask(g, '/api/command', { id: 'c', command: { ...r.command, ...given } });
      expect(a, `${r.command.method} on ${id}`).toMatchObject({ status: 200, body: { result: { answer: 'admitted' } } });
      expect((await inbox(g)).map((i) => i.id), `${r.command.method} on ${id}`).not.toContain(id);
    }
    expect(said).toEqual([]);
  });

  it('takes a dismissed item off the list', async () => {
    const g = gatewayOf('inbox');
    const id = 'approval_expired:11:g1.1';
    expect((await inbox(g)).map((i) => i.id)).toContain(id);
    await ask(g, '/api/needs-you/dismiss', { id });
    expect((await inbox(g)).map((i) => i.id)).not.toContain(id);
  });

  it('steers a message into a running turn, and holds the chat when it is stopped', async () => {
    const g = gatewayOf('everyday');
    await ask(g, '/api/messages', { id: 'm1', session: '3', text: 'Keep the old version too.' });
    const message = async () => (await ask(g, '/api/messages')).body.messages;
    await waitFor(async () => expect(await message()).toEqual([]));
    const turn = (await ask(g, '/api/sessions/3')).body.result.session.turn;
    expect(turn.state).toBe('running');
    const stop = { id: 's1', session: '3', commands: [{ id: 'c1', command: { method: 'turn.cancel', session: '3', turn: turn.turn } }] };
    expect((await ask(g, '/api/stop', stop)).body.hold.session).toBe('3');
    expect((await ask(g, '/api/sessions/3')).body.result.session.turn.state).toBe('ended');
    expect(said).toEqual([]);
  });

  it('says on the page what it has no answer for', async () => {
    const g = gatewayOf('everyday');
    expect((await ask(g, '/api/rooms')).status).toBe(501);
    expect((await ask(g, '/api/command', { id: 'c', command: { method: 'session.rename' } })).status).toBe(501);
    expect(said).toEqual([
      expect.stringContaining('no answer for GET /api/rooms'),
      expect.stringContaining('no answer for the command session.rename'),
    ]);
  });

  it('answers nothing but signing in to a device that is signed out', async () => {
    const g = gatewayOf('signed-out');
    expect((await ask(g, '/api/me')).status).toBe(401);
    expect((await ask(g, '/api/sign-in', { passphrase: 'x', device: 'iPhone' })).status).toBe(200);
    expect((await ask(g, '/api/me')).status).toBe(200);
  });
});

it('the made-up reply says that it is one', () => {
  expect(REPLY).toMatch(/made-up/);
});
