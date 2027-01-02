// A message's menu in an open chat, end to end through the client, with the
// gateway's answers and its event stream played by the test.

import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { EMPTY_CHATS } from '../data/chat/model';
import type { Quote } from '../data/chat/quote';
import { useReactions } from '../data/chat/reactions';
import { useChat } from '../data/chat/store';
import {
  assistant,
  CHAT_RESET,
  FakeOutbox,
  FakeSource,
  opening,
  prompt,
  script,
  TURN_1,
  wireView,
} from '../data/chat/test-fixtures';
import { useSession } from '../data/store';

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });

interface Kept {
  turn: string;
  at: string;
  level: number | null;
  tags: string[];
  why: string | null;
}

let outbox: FakeOutbox;
let state: string;
/** The gateway's reactions to the chat's messages, by cursor. */
let kept: Map<string, Kept>;
let refuse: boolean;
/** Every request but those for reactions, with its body. */
let others: string[];

const ANSWER = 'I will run **ls**.\n\nThen I say what is there.';

const events = () => {
  const s = script();
  return [
    s.ev('session.opening', opening()),
    s.ev('session.open', { instance: 1 }),
    s.ev('turn.started', prompt(TURN_1, 'List the files')),
    s.ev('turn.content', assistant(TURN_1, ANSWER)),
    s.ev('turn.ended', { turn: TURN_1, reason: 'completed' }),
    ...(state === 'closed' ? [s.ev('session.closed')] : []),
  ];
};

beforeAll(async () => {
  await import('./Chat');
});

beforeEach(() => {
  outbox = new FakeOutbox();
  state = 'open';
  kept = new Map();
  refuse = false;
  others = [];
  Element.prototype.scrollIntoView = vi.fn();
  vi.spyOn(console, 'warn').mockImplementation(() => {});
  vi.stubGlobal('EventSource', FakeSource);
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      if (url.startsWith('/api/reactions')) {
        if (init?.method !== 'POST') return json(200, { reactions: [...kept.values()] });
        if (refuse) return json(503, { gateway: { code: 'database_unavailable' } });
        const { turn, at, level, tags = [], why = null } = JSON.parse(String(init.body));
        const reaction = level === null ? null : { turn, at, level, tags, why };
        if (reaction) kept.set(at, reaction);
        else kept.delete(at);
        return json(200, { reaction });
      }
      others.push(`${url} ${String(init?.body ?? '')}`);
      if (url === '/api/me') {
        return json(200, {
          device: 'iPhone',
          expires_at: 1_900_000_000_000,
          kernel: { state: 'connected', owner: 'o1', generation: 3 },
        });
      }
      const view = wireView('1', { state, name: 'List the files', name_source: 'first_input' });
      if (url === '/api/sessions') return json(200, { result: { cursor: 'start', sessions: [view] } });
      if (url === '/api/sessions/1') return json(200, { result: { cursor: 'start', session: view } });
      if (url === '/api/sessions/1/turns') return json(200, { cursor: 'start', turns: [] });
      if (url.startsWith('/api/needs-you')) return json(200, { needs_you: { sources: [], items: [] } });
      const routed = outbox.route(url, init);
      return routed ? json(routed.status, routed.body) : json(404, {});
    }),
  );
});

/** As a page that is closed: nothing it knew is left. */
function leave() {
  cleanup();
  FakeSource.opened = [];
  useChat.setState({ ...EMPTY_CHATS, ...CHAT_RESET });
  useReactions.setState({ chats: {} });
  useSession.setState({ auth: { state: 'checking' }, kernel: null });
}

afterEach(() => {
  leave();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  window.history.pushState({}, '', '/');
});

const chatStream = () => FakeSource.opened.find((s) => s.readyState !== 2 && s.url.includes('&session=1'));

async function open() {
  window.history.pushState({}, '', '/chats/1');
  render(<App />);
  await vi.waitFor(() => expect(chatStream()).toBeDefined());
  await act(async () => {
    chatStream()?.send(...events());
    await new Promise((r) => setTimeout(r, 20));
  });
}

const messageFrom = (who: string) => screen.findByRole('group', { name: `Message from ${who}` });
const menuOf = async (who: 'Mitzo' | 'you') =>
  within(await messageFrom(who)).getByRole('button', { name: /^Message actions/ });
const press = (name: string | RegExp) => userEvent.click(screen.getByRole('button', { name }));
const choose = (name: string) => userEvent.click(screen.getByRole('menuitem', { name }));
const field = () => screen.getByRole('textbox', { name: 'Message Mitzo' });

describe('the menu', () => {
  it('is on the owner’s messages and the agent’s, and the reactions on the agent’s alone', async () => {
    await open();
    await userEvent.click(await menuOf('you'));
    const items = () => screen.getAllByRole('menuitem').map((i) => i.textContent);
    expect(items()).toEqual(['Reply', 'Copy text']);
    expect(screen.queryByRole('group', { name: 'React to this message' })).toBeNull();
    await userEvent.click(await menuOf('Mitzo'));
    expect(items()).toEqual(['Reply', 'Copy text']);
    const levels = within(screen.getByRole('group', { name: 'React to this message' }));
    expect(levels.getAllByRole('button').map((b) => b.textContent)).toEqual(['❤️', '👍', '👎', '😠']);
  });

  it('has no Reply in a chat that is closed', async () => {
    state = 'closed';
    await open();
    await userEvent.click(await menuOf('Mitzo'));
    expect(screen.getAllByRole('menuitem').map((i) => i.textContent)).toEqual(['Copy text']);
  });
});

describe('a reaction', () => {
  it('is given, given tags and a why, changed and taken away', async () => {
    await open();
    await userEvent.click(await menuOf('Mitzo'));
    await press("Don't like it");
    expect(await menuOf('Mitzo')).toHaveAccessibleName("Message actions, reacted Don't like it");
    expect(await menuOf('Mitzo')).toHaveTextContent('👎');
    // Its details open with it.
    await press('Wrong');
    await userEvent.type(screen.getByRole('textbox', { name: /^Why/ }), 'It did not look.');
    await press('Save details');
    await waitFor(() =>
      expect([...kept.values()]).toEqual([
        { turn: TURN_1, at: 'c1.4.0', level: -1, tags: ['wrong'], why: 'It did not look.' },
      ]),
    );
    await press('Edit details');
    expect(screen.getByRole('textbox', { name: /^Why/ })).toHaveValue('It did not look.');
    expect(screen.getByRole('button', { name: 'Wrong' })).toHaveAttribute('aria-pressed', 'true');
    // Another level starts anew, and a good one asks for no why.
    await press('Good');
    await waitFor(() => expect([...kept.values()]).toMatchObject([{ level: 1, tags: [], why: null }]));
    expect(screen.getByRole('button', { name: 'Save details' })).toBeVisible();
    expect(screen.queryByRole('textbox', { name: /^Why/ })).toBeNull();
    await press('Good');
    await waitFor(() => expect(kept.size).toBe(0));
    expect(await menuOf('Mitzo')).toHaveAccessibleName('Message actions');
  });

  it('is the same on another device, and one given there is here after a reconnect', async () => {
    await open();
    await userEvent.click(await menuOf('Mitzo'));
    await press('Very good');
    await waitFor(() => expect(kept.size).toBe(1));
    leave();
    await open();
    await waitFor(async () =>
      expect(await menuOf('Mitzo')).toHaveAccessibleName('Message actions, reacted Very good'),
    );
    // Changed elsewhere while this one was away.
    kept.set('c1.4.0', { turn: TURN_1, at: 'c1.4.0', level: -2, tags: [], why: null });
    await act(async () => chatStream()?.reconnect());
    await waitFor(async () =>
      expect(await menuOf('Mitzo')).toHaveAccessibleName('Message actions, reacted Very bad'),
    );
  });

  it('that could not be saved says so, and the earlier one comes back', async () => {
    kept.set('c1.4.0', { turn: TURN_1, at: 'c1.4.0', level: 1, tags: [], why: null });
    await open();
    await waitFor(async () =>
      expect(await menuOf('Mitzo')).toHaveAccessibleName('Message actions, reacted Good'),
    );
    refuse = true;
    await userEvent.click(await menuOf('Mitzo'));
    await press('Very bad');
    expect(await screen.findByText('Reaction not saved. Try again.')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Good' })).toHaveAttribute('aria-pressed', 'true');
    expect(await menuOf('Mitzo')).toHaveAccessibleName('Message actions, reacted Good');
  });

  it('reaches the gateway’s reactions and no other request', async () => {
    await open();
    await userEvent.click(await menuOf('Mitzo'));
    await press("Don't like it");
    await press('Sycophantic');
    await userEvent.type(screen.getByRole('textbox', { name: /^Why/ }), 'Too kind by half.');
    await press('Save details');
    await waitFor(() => expect([...kept.values()][0]?.why).toBe('Too kind by half.'));
    await choose('Reply');
    await userEvent.type(field(), 'Go on.');
    await press('Send message');
    await waitFor(() => expect(others.join('\n')).toContain('Go on.'));
    expect(others.join('\n')).not.toMatch(/sycophantic|too kind|👎|reaction|"level"|"tags"|"why"/i);
  });
});

describe('a reply', () => {
  const quoted = '> You wrote:\n> I will run **ls**.\n>\n> Then I say what is there.\n\nWhy?';
  const sent = () => [...outbox.messages.values()].map((m) => m.text);

  it('quotes the message in the sent text, and shows which part is the quote', async () => {
    await open();
    await userEvent.click(await menuOf('Mitzo'));
    await choose('Reply');
    expect(field()).toHaveFocus();
    const draft = screen.getByRole('group', { name: "Your reply's quote" });
    expect(draft).toHaveTextContent('I will run **ls**.');
    // The quote alone is nothing to send.
    expect(screen.getByRole('button', { name: 'Send message' })).toBeDisabled();
    await userEvent.type(field(), 'Why?');
    await press('Send message');
    await waitFor(() => expect(sent()).toEqual([quoted]));
    expect(screen.queryByRole('group', { name: "Your reply's quote" })).toBeNull();
    const row = screen.getByText('Why?');
    expect(row).toHaveTextContent(/^Why\?$/);
    expect(screen.getByRole('button', { name: /^Replying to: I will run/ })).toBeVisible();
  });

  it('is dropped with its button, and a message taken back returns as one', async () => {
    await open();
    await userEvent.click(await menuOf('you'));
    await choose('Reply');
    await press('Cancel reply');
    expect(screen.queryByRole('group', { name: "Your reply's quote" })).toBeNull();
    act(() => useChat.getState().setDraft('1', ''));
    await userEvent.click(await menuOf('Mitzo'));
    await choose('Reply');
    await userEvent.type(field(), 'Why?');
    await press('Send message');
    await userEvent.click(await screen.findByRole('button', { name: 'Take back' }));
    await waitFor(() => expect(field()).toHaveValue('Why?'));
    expect(screen.getByRole('group', { name: "Your reply's quote" })).toBeVisible();
  });

  it('goes to the message it quotes, and back', async () => {
    await open();
    await userEvent.click(await menuOf('Mitzo'));
    await choose('Reply');
    const quote = screen.getByRole('button', { name: /^Replying to/ });
    await userEvent.click(quote);
    const target = (await messageFrom('Mitzo')).closest('[data-message]');
    expect(target).toHaveClass('chat-reply-target');
    expect(target).toHaveFocus();
    await press('Back to reply');
    expect(quote).toHaveFocus();
    expect(target).not.toHaveClass('chat-reply-target');
    act(() => useChat.getState().setReply('1', { author: 'agent', text: 'Long gone.' }));
    await userEvent.click(screen.getByRole('button', { name: /^Replying to: Long gone/ }));
    const notice = 'The original message is not loaded in this chat.';
    expect(screen.getByText(notice)).toBeVisible();
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    fireEvent.click(screen.getByRole('button', { name: /^Replying to: Long gone/ }));
    act(() => void vi.advanceTimersByTime(10_000));
    vi.useRealTimers();
    expect(screen.queryByText(notice)).toBeNull();
  });

  it('has nothing to go back to once its quote is gone', async () => {
    await open();
    await userEvent.click(await menuOf('Mitzo'));
    await choose('Reply');
    await press(/^Replying to/);
    expect(screen.getByRole('button', { name: 'Back to reply' })).toBeVisible();
    await press('Cancel reply');
    expect(screen.queryByRole('button', { name: 'Back to reply' })).toBeNull();
    const target = (await messageFrom('Mitzo')).closest('[data-message]');
    expect(target).not.toHaveClass('chat-reply-target');
  });

  it('taken back joins what is in the composer, and leaves the reply chosen there', async () => {
    const takenBackTo = async (draft: string, reply: Quote | null) => {
      await open();
      await userEvent.click(await menuOf('Mitzo'));
      await choose('Reply');
      await userEvent.type(field(), 'Why?');
      await press('Send message');
      const back = await screen.findByRole('button', { name: 'Take back' });
      act(() => {
        useChat.getState().setDraft('1', draft);
        useChat.getState().setReply('1', reply);
      });
      await userEvent.click(back);
      await waitFor(() => expect(field()).toHaveValue(draft ? `${draft}\nWhy?` : 'Why?'));
      const quote = screen.getByRole('group', { name: "Your reply's quote" }).textContent;
      leave();
      outbox = new FakeOutbox();
      return quote;
    };
    const mine: Quote = { author: 'owner', text: 'List the files' };
    expect(await takenBackTo('', mine)).toContain('List the files');
    expect(await takenBackTo('And then?', mine)).toContain('List the files');
    expect(await takenBackTo('And then?', null)).toContain('I will run **ls**.');
  });
});

describe('the code', () => {
  const sources = import.meta.glob('../**/*.{ts,tsx}', { query: '?raw', import: 'default', eager: true });
  const withText = (what: RegExp) =>
    Object.entries(sources)
      .filter(([path, text]) => !/\.test\.tsx?$/.test(path) && what.test(String(text)))
      .map(([path]) => path.replace('../', ''))
      .sort();

  it('reads and writes reactions in the message’s menu, and nowhere else', () => {
    expect(withText(/['"`]\/api\/reactions/)).toEqual(['data/chat/reactions.ts']);
    expect(withText(/from '.*\/reactions'/)).toEqual([
      'components/chat/ChatMessage.tsx',
      'components/chat/MessageActions.tsx',
      'components/chat/ReactionPicker.tsx',
      'components/chat/Transcript.tsx',
    ]);
  });
});
