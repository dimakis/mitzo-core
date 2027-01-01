// The rooms controller: following a room from its cursor, and the owner's
// acts as the requests they make. No network: `fetch` and the stream are fakes.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { CHAT_RESET, FakeSource, opening, prompt, script, TURN_1, asEvent } from '../chat/test-fixtures';
import { applyEvents, EMPTY_CHATS } from '../chat/model';
import { useChat } from '../chat/store';
import { useSession } from '../store';
import { createRoomsStore, roomKey } from './store';
import { cycle, fold, SESSIONS, type WireEntry } from './test-fixtures';

type Answer = { status: number; body: unknown } | 'lost';
const ok: Answer = { status: 200, body: {} };

let requests: { url: string; body: Record<string, unknown> }[];
let answer: () => Answer;

function setup() {
  let n = 0;
  return createRoomsStore({
    factory: (url) => new FakeSource(url),
    schedule: (f) => f(),
    newId: () => `id${++n}`,
    fetchImpl: (async (url: string, init?: RequestInit) => {
      requests.push({ url, body: JSON.parse(String(init?.body)) });
      const a = answer();
      if (a === 'lost') throw new TypeError('fetch failed');
      return new Response(JSON.stringify(a.body), { status: a.status });
    }) as typeof fetch,
  });
}

const send = (...entries: WireEntry[]) => {
  for (const e of entries) FakeSource.latest().emit('entry', JSON.stringify(e), String(e.seq));
};

/** The members' sessions, each open; the ones named have a turn running. */
function members(...working: string[]) {
  let chats = EMPTY_CHATS;
  for (const [handle, session] of Object.entries(SESSIONS)) {
    const s = script(session, Number(session) * 100);
    const events = [s.ev('session.opening', opening()), s.ev('session.open', { instance: 1 })];
    if (working.includes(handle)) events.push(s.ev('turn.started', prompt(TURN_1, 'x')));
    chats = applyEvents(chats, events.map(asEvent));
  }
  useChat.setState(chats);
}

beforeEach(() => {
  requests = [];
  answer = () => ok;
  FakeSource.opened = [];
  vi.spyOn(console, 'warn').mockImplementation(() => {});
  useChat.setState({ ...CHAT_RESET, sessions: {}, cursor: 'start' });
  useSession.setState({
    auth: { state: 'signed_in', device: 'iPhone', expiresAt: 1 },
    kernel: { state: 'connected', owner: 'o1', generation: 3 },
    check: async () => {},
  });
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('following a room', () => {
  it('a reconnecting client shows the same room from its cursor', async () => {
    vi.useFakeTimers();
    const store = setup();
    const { entries } = cycle();
    store.getState().openRoom('r1');
    expect(FakeSource.latest().url).toBe('/api/rooms/r1/entries?after=start');
    send(...entries.slice(0, 10));
    FakeSource.latest().closeFromServer();
    await vi.advanceTimersByTimeAsync(0);
    expect(store.getState().rooms.r1.stream).toEqual({ state: 'reopening', inMs: 1000 });
    await vi.advanceTimersByTimeAsync(1000);
    expect(FakeSource.latest().url).toBe('/api/rooms/r1/entries?after=10');
    // The gateway may repeat one: it is folded once.
    send(...entries.slice(9));
    expect(store.getState().rooms.r1.room).toEqual(fold(entries));
    expect(store.getState().rooms.r1.stream).toEqual({ state: 'live' });
  });

  it('a room left and opened again goes on from where it was', () => {
    const store = setup();
    const { entries } = cycle();
    const close = store.getState().openRoom('r1');
    send(...entries.slice(0, 5));
    close();
    expect(store.getState().rooms.r1.stream).toEqual({ state: 'idle' });
    store.getState().openRoom('r1');
    expect(FakeSource.latest().url).toBe('/api/rooms/r1/entries?after=5');
  });

  it('a refused read is shown, and not retried', () => {
    const store = setup();
    store.getState().openRoom('r1');
    FakeSource.latest().emit('refused', JSON.stringify({ code: 'forbidden' }));
    expect(store.getState().rooms.r1.stream).toMatchObject({ state: 'refused', refusal: { code: 'forbidden' } });
    expect(FakeSource.opened).toHaveLength(1);
  });
});

describe('the owner’s post', () => {
  it('names its recipients as data, and is this device’s until the log has it', async () => {
    const store = setup();
    store.getState().openRoom('r1');
    await store.getState().post('r1', { text: 'Look, @builder', mentions: ['reviewer'], link: 4 });
    expect(requests).toEqual([
      { url: '/api/rooms/r1/posts', body: { id: 'id1', text: 'Look, @builder', mentions: ['reviewer'], link: 4 } },
    ]);
    expect(Object.keys(store.getState().posts)).toEqual(['id1']);
    send({ seq: 1, at: 1, author: 'owner', kind: 'message', text: 'x', mentions: ['reviewer'], post: 'id1' });
    expect(store.getState().posts).toEqual({});
  });

  it('one whose answer was lost is sent again under the same ID, and cannot be taken back', async () => {
    const store = setup();
    answer = () => 'lost';
    await store.getState().post('r1', { text: 'Hi', mentions: [] });
    const key = roomKey.post('id1');
    expect(useChat.getState().actions[key]?.state).toBe('uncertain');
    store.getState().takeBack('id1');
    expect(Object.keys(store.getState().posts)).toEqual(['id1']);
    expect(store.getState().posts.id1.accepted).toBeUndefined();
    answer = () => ok;
    await useChat.getState().retry(key);
    expect(requests[1]).toEqual(requests[0]);
    expect(useChat.getState().actions[key]).toBeUndefined();
    expect(store.getState().posts.id1.accepted).toBe(true);
  });

  it('one the log has before the gateway answers stays settled', async () => {
    const store = setup();
    store.getState().openRoom('r1');
    answer = () => {
      send({ seq: 1, at: 1, author: 'owner', kind: 'message', text: 'Hi', mentions: [], post: 'id1' });
      return ok;
    };
    await store.getState().post('r1', { text: 'Hi', mentions: [] });
    expect(store.getState().posts).toEqual({});
  });

  it('one the gateway refused goes back to the composer', async () => {
    const store = setup();
    answer = () => ({ status: 400, body: { gateway: { code: 'bad_request' } } });
    await store.getState().post('r1', { text: 'Hi', mentions: ['planner'] });
    store.getState().takeBack('id1');
    expect(store.getState().drafts.r1).toMatchObject({ text: 'Hi', mentions: ['planner'] });
    expect(store.getState().posts).toEqual({});
    expect(useChat.getState().actions).toEqual({});
  });
});

describe('the owner’s acts', () => {
  async function opened(until: 'stop' | 'go') {
    const store = setup();
    const c = cycle(until);
    store.getState().openRoom('r1');
    send(...c.entries);
    return { store, c };
  }

  it('a tap names the hold it answers', async () => {
    const { store, c } = await opened('stop');
    await store.getState().tap('r1', 'not_yet');
    expect(requests).toEqual([{ url: '/api/rooms/r1/taps', body: { id: 'id1', hold: c.entries.at(-1)?.seq, tap: 'not_yet' } }]);
  });

  it('a tap with nothing held sends nothing', async () => {
    const { store } = await opened('go');
    expect(await store.getState().tap('r1', 'continue')).toBe(false);
    expect(requests).toEqual([]);
  });

  it('the composer’s Stop cancels current turns and nothing else (decision 11)', async () => {
    const { store } = await opened('go');
    members('planner', 'builder');
    const command = vi.fn(async () => true);
    useChat.setState({ command });
    await store.getState().stopTalking('r1');
    expect(command.mock.calls).toEqual([
      [roomKey.cancel('11'), { method: 'turn.cancel', session: '11', turn: TURN_1 }],
      [roomKey.cancel('13'), { method: 'turn.cancel', session: '13', turn: TURN_1 }],
    ]);
    expect(requests).toEqual([]);
  });

  it('stopping the room is one request: the hold’s members, and a restart for each', async () => {
    const { store } = await opened('go');
    members('builder');
    await store.getState().stop('r1');
    expect(requests).toHaveLength(1);
    const { url, body } = requests[0];
    expect(url).toBe('/api/rooms/r1/stop');
    expect(body.members).toEqual(['planner', 'reviewer', 'builder']);
    expect(body.commands).toEqual(
      ['11', '12', '13'].map((session, i) => ({
        id: `id${i + 1}`,
        owner: 'o1',
        generation: 3,
        command: { method: 'session.restart', session, instance: 1 },
      })),
    );
  });

  it('one member can be stopped alone, also when its state is not read yet', async () => {
    const { store } = await opened('go');
    await store.getState().stop('r1', ['builder']);
    expect(requests[0].body).toMatchObject({ members: ['builder'], commands: [] });
  });

  it('a stop that cannot be made says so, and sends nothing', async () => {
    const { store } = await opened('go');
    members();
    useSession.setState({ kernel: null });
    expect(await store.getState().stop('r1')).toBe(false);
    expect(requests).toEqual([]);
    expect(useChat.getState().actions[roomKey.stop('r1')]).toMatchObject({
      state: 'refused',
      refusal: { code: 'kernel_unreachable' },
    });
  });

  it('the budget is set by request', async () => {
    const { store } = await opened('go');
    await store.getState().setBudget('r1', 12);
    expect(requests[0]).toEqual({ url: '/api/rooms/r1/budget', body: { id: 'id1', budget: 12 } });
  });
});
