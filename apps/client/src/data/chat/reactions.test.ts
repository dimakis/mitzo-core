// The reactions store, over a gateway that keeps them as the real one does.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  createReactionsStore,
  notSaved,
  reactionTo,
  type MessageName,
  type Reaction,
} from './reactions';

const M: MessageName = { turn: '1'.repeat(32), at: 'c1.4.0' };
const OTHER: MessageName = { turn: '1'.repeat(32), at: 'c1.9.0' };
const GOOD: Reaction = { level: 1, tags: ['insight'] };
const BAD: Reaction = { level: -1, tags: ['wrong', 'lazy'], why: 'It did not check.' };

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });

/** The gateway: the newest change of each message, and each request ID once. */
function fakeGateway() {
  const kept = new Map<string, Record<string, unknown>>();
  const done = new Map<string, unknown>();
  const posts: Record<string, unknown>[] = [];
  const gateway = {
    kept,
    posts,
    /** Answers in place of the gateway, once each; `lost` loses an answer after the change was made. */
    next: [] as (Response | 'lost' | Promise<unknown>)[],
    fetch: async (url: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
      const now = gateway.next.shift();
      if (now instanceof Response) return now;
      if (now instanceof Promise) await now;
      if (init?.method !== 'POST') {
        expect(String(url)).toBe('/api/reactions?session=1');
        return json(200, { reactions: [...kept.values()] });
      }
      const { id, session: _session, ...change } = JSON.parse(String(init.body));
      posts.push({ id, ...change });
      if (!done.has(id)) {
        const is = change.level === null ? null : { tags: [], why: null, ...change };
        if (is) kept.set(change.at, is);
        else kept.delete(change.at);
        done.set(id, is);
      }
      if (now === 'lost') throw new TypeError('network');
      return json(200, { reaction: done.get(id) });
    },
  };
  return gateway;
}

let gateway: ReturnType<typeof fakeGateway>;
let warn: ReturnType<typeof vi.spyOn>;
beforeEach(() => {
  gateway = fakeGateway();
  warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
});
afterEach(() => vi.restoreAllMocks());

function device() {
  const store = createReactionsStore({ fetchImpl: gateway.fetch as typeof fetch, retryMs: 0 });
  return {
    load: () => store.getState().load('1'),
    react: (r: Reaction | null, m = M) => store.getState().react('1', m, r),
    shows: (m = M) => reactionTo(store.getState().chats['1'], m),
    failed: (m = M) => notSaved(store.getState().chats['1'], m),
    read: () => store.getState().chats['1']?.read,
  };
}

const refused = (status: number, code: string) => json(status, { gateway: { code } });

describe('a reaction', () => {
  it('shows at once, and another device reads it with its tags and why', async () => {
    const a = device();
    const sent = a.react(BAD);
    expect(a.shows()).toEqual(BAD);
    await sent;
    expect(a.shows()).toEqual(BAD);
    expect(a.failed()).toBe(false);
    const b = device();
    await b.load();
    expect(b.shows()).toEqual(BAD);
    expect(b.shows(OTHER)).toBeUndefined();
  });

  it('is changed and taken away, one request at a time and the last one stays', async () => {
    const a = device();
    await Promise.all([a.react(GOOD), a.react(BAD), a.react(null), a.react(GOOD)]);
    expect(gateway.posts.map((p) => p.level)).toEqual([1, -1, null, 1]);
    expect(new Set(gateway.posts.map((p) => p.id)).size).toBe(4);
    expect(a.shows()).toEqual(GOOD);
    await a.react(null);
    expect(a.shows()).toBeUndefined();
    expect(gateway.kept.size).toBe(0);
  });

  it('that is refused says so, and the earlier one comes back', async () => {
    const a = device();
    await a.react(GOOD);
    gateway.next = [refused(503, 'database_unavailable')];
    const sent = a.react(BAD);
    expect(a.shows()).toEqual(BAD);
    await sent;
    expect(a.shows()).toEqual(GOOD);
    expect(a.failed()).toBe(true);
    // The warning names neither the reaction nor its why.
    expect(JSON.stringify(warn.mock.calls)).toContain('database_unavailable');
    expect(JSON.stringify(warn.mock.calls)).not.toMatch(/did not check|wrong|lazy|level/);
    // The next one that is saved clears it.
    await a.react(BAD);
    expect(a.failed()).toBe(false);
    expect(a.shows()).toEqual(BAD);
  });

  it('whose answer was lost is sent again under the same ID', async () => {
    const a = device();
    gateway.next = ['lost'];
    await a.react(GOOD);
    expect(gateway.posts).toHaveLength(2);
    expect(gateway.posts[0].id).toBe(gateway.posts[1].id);
    expect(a.shows()).toEqual(GOOD);
    expect(a.failed()).toBe(false);
  });

  it('whose answer is lost each time is read again, and is not called unsaved when it was saved', async () => {
    const a = device();
    gateway.next = ['lost', 'lost', 'lost'];
    await a.react(GOOD);
    await vi.waitFor(() => expect(a.shows()).toEqual(GOOD));
    expect(a.failed()).toBe(false);
  });
});

describe('a read of the chat’s reactions', () => {
  it('does not undo a change answered for while it was out', async () => {
    const a = device();
    let answer = () => {};
    const slow = new Response(JSON.stringify({ reactions: [] }), {
      headers: { 'Content-Type': 'application/json' },
    });
    const fetched = gateway.fetch;
    gateway.fetch = async (url, init) => {
      if (init?.method === 'POST') return fetched(url, init);
      await new Promise<void>((done) => (answer = done));
      return slow;
    };
    const store = createReactionsStore({ fetchImpl: gateway.fetch as typeof fetch });
    const reading = store.getState().load('1');
    await vi.waitFor(() => expect(answer.toString()).not.toBe('() => {}'));
    await store.getState().react('1', M, GOOD);
    answer();
    await reading;
    expect(reactionTo(store.getState().chats['1'], M)).toEqual(GOOD);
    expect(a.shows()).toBeUndefined();
  });

  it('that fails says so, and keeps what was read before', async () => {
    const a = device();
    await a.react(GOOD);
    await a.load();
    gateway.next = [refused(503, 'database_unavailable')];
    await a.load();
    expect(a.read()).toBe('failed');
    expect(a.shows()).toEqual(GOOD);
    await a.load();
    expect(a.read()).toBe('ready');
  });

  it.each([{}, { reactions: [{ turn: 't', at: 'a', level: 7, tags: [], why: null }] }])(
    'that it cannot read is a failed one: %j',
    async (body) => {
      const a = device();
      gateway.next = [json(200, body)];
      await a.load();
      expect(a.read()).toBe('failed');
    },
  );
});
