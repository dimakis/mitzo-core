import { act } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Gateway, Result } from '../gateway';
import { useSession } from '../store';
import {
  createChatStore,
  isAfter,
  actionKey,
  type ChatDeps,
  type CommandEnvelope,
} from './store';
import { sendAgainId } from './outbox';
import {
  FakeOutbox,
  FakeSource,
  opening,
  prompt,
  script,
  stopAdmitted,
  STEER_1,
  TURN_1,
  TURN_2,
  waitingSession,
  wireView,
} from './test-fixtures';

const signedIn = { state: 'signed_in', device: 'iPhone', expiresAt: 1 } as const;
const connected = { state: 'connected', owner: 'o1', generation: 3 } as const;

type CommandFn = Gateway['command'];

function setup(
  command: CommandFn = async () => admitted,
  deps: Partial<ChatDeps> & Partial<Pick<Gateway, 'sessions' | 'session' | 'turns'>> & { outbox?: FakeOutbox } = {},
) {
  let n = 0;
  const sent: unknown[] = [];
  const outbox = deps.outbox ?? new FakeOutbox();
  // The gateway's outbox routes, over the fake that answers them.
  const routes = outbox.gateway();
  const gateway: Gateway = {
    signIn: async () => ({ ok: false, refusal: { source: 'network', code: 'unreachable' } }),
    signOut: async () => ({ ok: true, value: null }),
    me: async () => ({ ok: false, refusal: { source: 'network', code: 'unreachable' } }),
    async command(envelope) {
      sent.push(envelope);
      return command(envelope);
    },
    sessions: deps.sessions ?? (async () => ({ ok: true, value: { cursor: 'start', value: [] } })),
    session: deps.session ?? (async () => ({ ok: false, refusal: { source: 'network', code: 'unreachable' } })),
    // No turn starts: a chat is read from the start, unless a test gives some.
    turns: deps.turns ?? (async () => ({ ok: true, value: { cursor: 'start', value: [] } })),
    registerPush: async () => ({ ok: true, value: null }),
    devices: async () => ({ ok: true, value: [] }),
    removeDevice: async () => ({ ok: true, value: null }),
    renewLogin: async () => ({ ok: true, value: { device: 'd', expiresAt: 0 } }),
    needsYou: async () => ({ ok: false, refusal: { source: 'network', code: 'unreachable' } }),
    postMessage: routes.postMessage,
    messages: routes.messages,
    takeBack: routes.takeBack,
    sendMessage: routes.sendMessage,
    stop: routes.stop,
    liftHold: routes.liftHold,
    dismissNeedsYou: async () => ({ ok: false, refusal: { source: 'network', code: 'unreachable' } }),
  };
  const { sessions: _s, session: _r, turns: _t, outbox: _o, ...rest } = deps;
  const store = createChatStore({
    gateway,
    factory: (url) => new FakeSource(url),
    schedule: (f) => f(),
    newId: () => `x${++n}`,
    ...rest,
  });
  return { store, sent, outbox };
}

const admitted: Result<unknown> = {
  ok: true,
  value: { answer: 'admitted', receipt: { command: 'x1', step: 9, admitted: { result: 'applied' } } },
};

beforeEach(() => {
  useSession.setState({ auth: signedIn, kernel: connected });
});

afterEach(() => {
  FakeSource.opened = [];
  vi.useRealTimers();
  vi.restoreAllMocks();
  useSession.setState({ auth: { state: 'checking' }, kernel: null });
});

/** Lets pending promises (the list read) settle. */
async function settle() {
  for (let i = 0; i < 10; i++) await Promise.resolve();
}

/** Starts following and waits until the stream is open. */
async function follow(store: ReturnType<typeof setup>['store']) {
  const stop = store.getState().follow();
  await settle();
  return stop;
}

describe('following the kernel', () => {
  it('reads the log from the start and folds it into the chats', async () => {
    const { store } = setup();
    await follow(store);
    expect(FakeSource.latest().url).toBe('/api/events?after=start');
    FakeSource.latest().send(...waitingSession());
    expect(store.getState().cursor).toBe('c1.6.0');
    expect(store.getState().sessions['1'].view.awaiting_approval).toBe(true);
  });

  it('folds a burst of events in one update', async () => {
    const flushes: (() => void)[] = [];
    const { store } = setup(undefined, { schedule: (f) => flushes.push(f) });
    const listener = vi.fn();
    store.subscribe(listener);
    await follow(store);
    listener.mockClear();
    FakeSource.latest().send(...waitingSession());
    expect(flushes).toHaveLength(1);
    expect(listener).not.toHaveBeenCalled();
    flushes[0]();
    expect(listener).toHaveBeenCalledTimes(1);
    expect(store.getState().cursor).toBe('c1.6.0');
  });

  it('resumes after a closed stream from the last cursor, with no gap and no duplicate', async () => {
    vi.useFakeTimers();
    useSession.setState({ check: async () => {} });
    const { store } = setup();
    await follow(store);
    const events = waitingSession();
    FakeSource.latest().send(...events.slice(0, 3));
    await act(async () => {
      FakeSource.latest().closeFromServer();
      await Promise.resolve();
    });
    expect(store.getState().stream).toEqual({ state: 'reopening', inMs: 1000 });
    await act(async () => {
      vi.advanceTimersByTime(1000);
    });
    expect(FakeSource.opened).toHaveLength(2);
    expect(FakeSource.latest().url).toBe('/api/events?after=c1.3.0');
    expect(store.getState().stream).toEqual({ state: 'live' });
    // A repeated event is not folded twice.
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    FakeSource.latest().send(events[2], ...events.slice(3));
    expect(warn).toHaveBeenCalledTimes(1);
    const s = store.getState().sessions['1'];
    expect(s.items.map((i) => i.key)).toEqual(['c1.3.0', 'c1.4.0', 'c1.5.0']);
  });

  it('cut at every event, resuming gives the same chats as one read', async () => {
    vi.useFakeTimers();
    useSession.setState({ check: async () => {} });
    const events = waitingSession();
    const whole = setup().store;
    await follow(whole);
    FakeSource.latest().send(...events);
    const expected = whole.getState().sessions;

    const { store } = setup();
    await follow(store);
    for (const e of events) {
      FakeSource.latest().send(e);
      await act(async () => {
        FakeSource.latest().closeFromServer();
        await Promise.resolve();
      });
      await act(async () => {
        vi.advanceTimersByTime(1000);
      });
      expect(FakeSource.latest().url).toBe(`/api/events?after=${e.cursor}`);
    }
    expect(store.getState().sessions).toEqual(expected);
  });

  it("keeps the kernel's read refusal as the stream's state, and does not reopen", async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const { store } = setup();
    await follow(store);
    FakeSource.latest().emit('refused', JSON.stringify({ code: 'history_rotated' }));
    expect(store.getState().stream).toEqual({
      state: 'refused',
      refusal: { source: 'read', code: 'history_rotated' },
    });
    expect(useSession.getState().kernel).toEqual(connected);
    expect(FakeSource.opened).toHaveLength(1);
  });

  it('a login that ended on the stream signs the device out', async () => {
    const { store } = setup();
    await follow(store);
    FakeSource.latest().emit('login', JSON.stringify({ code: 'login_expired' }));
    expect(useSession.getState().auth).toEqual({
      state: 'signed_out',
      reason: { source: 'gateway', code: 'login_expired' },
    });
  });

  it('does not reopen once the device is signed out', async () => {
    vi.useFakeTimers();
    useSession.setState({
      check: async () => useSession.setState({ auth: { state: 'signed_out' } }),
    });
    const { store } = setup();
    await follow(store);
    await act(async () => {
      FakeSource.latest().closeFromServer();
      await Promise.resolve();
    });
    await act(async () => {
      vi.advanceTimersByTime(60_000);
    });
    expect(FakeSource.opened).toHaveLength(1);
  });

  it('stopping closes the stream; following again resumes from the cursor', async () => {
    const { store } = setup();
    const stop = await follow(store);
    FakeSource.latest().send(...waitingSession().slice(0, 2));
    stop();
    expect(FakeSource.latest().readyState).toBe(2);
    await follow(store);
    expect(FakeSource.latest().url).toBe('/api/events?after=c1.2.0');
  });

  it('passes the gateway status to the session store', async () => {
    const { store } = setup();
    await follow(store);
    FakeSource.latest().emit('status', JSON.stringify({ state: 'unreachable', code: 'kernel_unreachable' }));
    expect(useSession.getState().kernel).toEqual({ state: 'unreachable', code: 'kernel_unreachable' });
  });
});

/** A store that has read `events`. */
async function withEvents(
  events: ReturnType<typeof waitingSession>,
  command?: CommandFn,
  deps: Parameters<typeof setup>[1] = {},
) {
  const t = setup(command, deps);
  await follow(t.store);
  FakeSource.latest().send(...events);
  // The listing the connection asked for settles before the test's own
  // actions: its answer, landing later, could remove a pending message
  // the gateway has, or fold around whatever the test does next.
  for (let i = 0; i < 200 && t.store.getState().outboxRead.state === 'idle'; i++) {
    await Promise.resolve();
  }
  return t;
}

const opened = () => {
  const s = script();
  return [s.ev('session.opening', opening()), s.ev('session.open', { instance: 1 })];
};

describe("the owner's messages and stops", () => {
  it('sends a message to the gateway, which decides turn or steer and holds it until it can go', async () => {
    const { store, sent, outbox } = await withEvents(opened());
    expect(await store.getState().send('1', 'hello')).toBe(true);
    expect(outbox.of('post')).toEqual([{ kind: 'post', body: { id: 'x1', session: '1', text: 'hello' } }]);
    // The kernel command is the gateway's to make, not this device's.
    expect(sent).toEqual([]);
    expect(store.getState().outbox.messages['x1']).toMatchObject({
      id: 'x1',
      session: '1',
      text: 'hello',
      rev: 1,
      state: 'waiting',
      behind: { reason: 'queued' },
    });
    expect(store.getState().actions).toEqual({});
  });

  it('a message written offline is delivered once when the connection returns', async () => {
    const { store, outbox } = await withEvents(opened());
    outbox.offline = true;
    expect(await store.getState().send('1', 'hello')).toBe(false);
    expect(store.getState().outbox.pending['x1']).toMatchObject({
      id: 'x1',
      session: '1',
      text: 'hello',
      retries: true,
    });
    // The stream connects again: the same ID is posted, and once.
    outbox.offline = false;
    await act(async () => {
      FakeSource.list().reconnect();
      await settle();
    });
    expect(outbox.of('post')).toEqual([{ kind: 'post', body: { id: 'x1', session: '1', text: 'hello' } }]);
    expect(store.getState().outbox.pending['x1']).toBeUndefined();
    expect(store.getState().outbox.messages['x1']).toMatchObject({ state: 'waiting' });
  });

  it('a message the gateway refuses for its content is not posted again', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const outbox = new FakeOutbox();
    outbox.intercept = (kind) =>
      kind === 'post' ? { status: 400, body: { gateway: { code: 'bad_request' } } } : undefined;
    const { store } = await withEvents(opened(), undefined, { outbox });
    expect(await store.getState().send('1', 'hello')).toBe(false);
    expect(store.getState().outbox.pending['x1']).toMatchObject({ retries: false });
    await act(async () => {
      FakeSource.list().reconnect();
      await settle();
    });
    expect(outbox.of('post')).toHaveLength(1);
  });

  it('an outbox event newer than the held copy replaces it; an older one does not', async () => {
    const { store, outbox } = await withEvents(waitingSession());
    await store.getState().send('1', 'hello');
    FakeSource.list().outbox(outbox.set('x1', { state: 'sending' }));
    expect(store.getState().outbox.messages['x1'].state).toBe('sending');
    // A copy from before the change (a lower `rev`) changes nothing.
    const stale = { ...outbox.messages.get('x1')!, rev: 1 };
    FakeSource.list().outbox({ message: stale });
    expect(store.getState().outbox.messages['x1'].state).toBe('sending');
  });

  it('lists the messages and holds again at every connection, dropping what finished', async () => {
    const { store, outbox } = await withEvents(waitingSession());
    await store.getState().send('1', 'hello');
    // The message was sent while this device was away.
    outbox.set('x1', { state: 'sent', outcome: 'turn' });
    await act(async () => {
      FakeSource.list().reconnect();
      await settle();
    });
    expect(store.getState().outbox.messages['x1']).toBeUndefined();
    expect(store.getState().outboxRead).toEqual({ state: 'read' });
  });

  it('takes a waiting message back into the composer', async () => {
    const { store, outbox } = await withEvents(opened());
    await store.getState().send('1', 'hello');
    expect(await store.getState().takeBack('x1')).toBe(true);
    expect(outbox.of('take_back')).toEqual([{ kind: 'take_back', id: 'x1' }]);
    expect(store.getState().drafts['1']).toBe('hello');
    expect(store.getState().outbox.messages['x1'].state).toBe('taken_back');
  });

  it('a message the gateway is sending cannot be taken back', async () => {
    const { store, outbox } = await withEvents(waitingSession());
    await store.getState().send('1', 'hello');
    FakeSource.list().outbox(outbox.set('x1', { state: 'sending' }));
    expect(await store.getState().takeBack('x1')).toBe(false);
  });

  it('a take-back the gateway refuses says so, and the message stays', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const outbox = new FakeOutbox();
    outbox.intercept = (kind) =>
      kind === 'take_back' ? { status: 409, body: { gateway: { code: 'not_waiting' } } } : undefined;
    const { store } = await withEvents(opened(), undefined, { outbox });
    await store.getState().send('1', 'hello');
    expect(await store.getState().takeBack('x1')).toBe(false);
    expect(store.getState().actions[actionKey.message('x1')]).toEqual({
      state: 'refused',
      refusal: { source: 'gateway', code: 'not_waiting' },
    });
    expect(store.getState().outbox.messages['x1'].state).toBe('waiting');
  });

  it('a pending message the gateway refused to store is taken back at once, without asking it', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const outbox = new FakeOutbox();
    outbox.intercept = (kind) =>
      kind === 'post' ? { status: 400, body: { gateway: { code: 'bad_request' } } } : undefined;
    const { store } = await withEvents(opened(), undefined, { outbox });
    expect(await store.getState().send('1', 'hello')).toBe(false);
    expect(store.getState().outbox.pending['x1']).toMatchObject({ retries: false, maybeStored: false });
    expect(await store.getState().takeBack('x1')).toBe(true);
    expect(store.getState().drafts['1']).toBe('hello');
    expect(store.getState().outbox.pending['x1']).toBeUndefined();
    expect(outbox.of('take_back')).toEqual([]);
  });

  it('a pending message whose post was lost, taken back through a gateway that never stored it, comes back at once', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const outbox = new FakeOutbox();
    outbox.intercept = (kind) =>
      kind === 'post' ? { status: 502, body: { gateway: { code: 'outcome_unknown' } } } : undefined;
    const { store } = await withEvents(opened(), undefined, { outbox });
    expect(await store.getState().send('1', 'hello')).toBe(false);
    expect(store.getState().outbox.pending['x1']).toMatchObject({ maybeStored: true });
    outbox.intercept = () => undefined;
    expect(await store.getState().takeBack('x1')).toBe(true);
    expect(store.getState().drafts['1']).toBe('hello');
    expect(store.getState().outbox.pending['x1']).toBeUndefined();
    expect(store.getState().actions[actionKey.message('x1')]).toBeUndefined();
  });

  it('a take-back of a pending message whose answer was lost blocks its post until the device learns what became of it', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const outbox = new FakeOutbox();
    outbox.intercept = (kind) =>
      kind === 'post' || kind === 'take_back'
        ? { status: 502, body: { gateway: { code: 'outcome_unknown' } } }
        : undefined;
    const { store } = await withEvents(opened(), undefined, { outbox });
    expect(await store.getState().send('1', 'hello')).toBe(false);
    expect(store.getState().outbox.pending['x1']).toMatchObject({ maybeStored: true });
    expect(await store.getState().takeBack('x1')).toBe(false);
    expect(store.getState().actions[actionKey.message('x1')]).toMatchObject({
      state: 'uncertain',
      request: { kind: 'take_back', id: 'x1' },
    });
    // No post of it goes out meanwhile, not even when the connection returns.
    expect(store.getState().outbox.pending['x1']).toMatchObject({ retries: false });
    outbox.intercept = () => undefined;
    await act(async () => {
      FakeSource.list().reconnect();
      await settle();
    });
    expect(outbox.of('post')).toHaveLength(1);
    expect(store.getState().outbox.pending['x1']).toBeDefined();
    // The gateway says at last, as an event, that it was taken back: the
    // text returns to the composer however late the news arrives.
    FakeSource.list().outbox({
      message: {
        id: 'x1',
        session: '1',
        text: 'hello',
        seq: 1,
        rev: 2,
        state: 'taken_back',
        as_turn: false,
        unsettled: false,
      },
    });
    expect(store.getState().drafts['1']).toBe('hello');
    expect(store.getState().outbox.pending['x1']).toBeUndefined();
  });

  it('a take-back whose answer was lost returns the text when it is taken back again', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const outbox = new FakeOutbox();
    outbox.intercept = (kind) =>
      kind === 'take_back' ? { status: 502, body: { gateway: { code: 'outcome_unknown' } } } : undefined;
    const { store } = await withEvents(opened(), undefined, { outbox });
    await store.getState().send('1', 'hello');
    expect(await store.getState().takeBack('x1')).toBe(false);
    const key = actionKey.message('x1');
    expect(store.getState().actions[key]).toMatchObject({
      state: 'uncertain',
      request: { kind: 'take_back', id: 'x1' },
    });
    expect(store.getState().drafts['1']).toBeUndefined();
    outbox.intercept = () => undefined;
    expect(await store.getState().retry(key)).toBe(true);
    expect(store.getState().drafts['1']).toBe('hello');
    expect(store.getState().actions[key]).toBeUndefined();
    expect(store.getState().outbox.messages['x1'].state).toBe('taken_back');
  });

  it('a take-back tried again that the gateway now refuses, because the message is going, returns nothing to the composer', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const outbox = new FakeOutbox();
    outbox.intercept = (kind) =>
      kind === 'take_back' ? { status: 502, body: { gateway: { code: 'outcome_unknown' } } } : undefined;
    const { store } = await withEvents(opened(), undefined, { outbox });
    await store.getState().send('1', 'hello');
    expect(await store.getState().takeBack('x1')).toBe(false);
    // The message is being sent, so the gateway refuses the retry outright.
    outbox.intercept = () => undefined;
    FakeSource.list().outbox(outbox.set('x1', { state: 'sending' }));
    const key = actionKey.message('x1');
    expect(await store.getState().retry(key)).toBe(false);
    expect(store.getState().actions[key]).toMatchObject({
      state: 'refused',
      refusal: { source: 'gateway', code: 'not_waiting' },
    });
    expect(store.getState().drafts['1']).toBeUndefined();
  });

  it('a take-back tried again of a message the gateway never stored comes back at once', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const outbox = new FakeOutbox();
    outbox.intercept = (kind) =>
      kind === 'post' || kind === 'take_back'
        ? { status: 502, body: { gateway: { code: 'outcome_unknown' } } }
        : undefined;
    const { store } = await withEvents(opened(), undefined, { outbox });
    expect(await store.getState().send('1', 'hello')).toBe(false);
    expect(await store.getState().takeBack('x1')).toBe(false);
    const key = actionKey.message('x1');
    expect(store.getState().actions[key]).toMatchObject({ state: 'uncertain' });
    // The gateway never stored the post, so it knows no such message.
    outbox.intercept = () => undefined;
    expect(await store.getState().retry(key)).toBe(true);
    expect(store.getState().drafts['1']).toBe('hello');
    expect(store.getState().outbox.pending['x1']).toBeUndefined();
    expect(store.getState().actions[key]).toBeUndefined();
  });

  it('a take-back the gateway carried out, whose answer was lost, returns the text when asked again', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const outbox = new FakeOutbox();
    outbox.intercept = (kind) =>
      kind === 'take_back' ? { status: 502, body: { gateway: { code: 'outcome_unknown' } } } : undefined;
    const { store } = await withEvents(opened(), undefined, { outbox });
    await store.getState().send('1', 'hello');
    expect(await store.getState().takeBack('x1')).toBe(false);
    // The gateway carried the take-back out; the answer was lost on its way
    // back, so the retry must not read as a refusal (it would look the same
    // as a message being sent).
    outbox.set('x1', { state: 'taken_back' });
    outbox.intercept = () => undefined;
    const key = actionKey.message('x1');
    expect(await store.getState().retry(key)).toBe(true);
    expect(store.getState().drafts['1']).toBe('hello');
    expect(store.getState().outbox.messages['x1'].state).toBe('taken_back');
    expect(store.getState().actions[key]).toBeUndefined();
  });

  it('a message taken back at the gateway while this device was away returns its text when it can ask again', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const outbox = new FakeOutbox();
    outbox.intercept = (kind) =>
      kind === 'take_back' ? { status: 502, body: { gateway: { code: 'outcome_unknown' } } } : undefined;
    const { store } = await withEvents(opened(), undefined, { outbox });
    await store.getState().send('1', 'hello');
    expect(await store.getState().takeBack('x1')).toBe(false);
    // The gateway carried it out while the answer was lost: the listing no
    // longer has the message, and only the gateway can say which way it
    // finished — taken back, or sent — so it is asked, not guessed.
    outbox.set('x1', { state: 'taken_back' });
    outbox.intercept = () => undefined;
    await act(async () => {
      FakeSource.list().reconnect();
      await settle();
    });
    expect(store.getState().drafts['1']).toBe('hello');
    expect(store.getState().outbox.messages['x1'].state).toBe('taken_back');
    expect(store.getState().actions[actionKey.message('x1')]).toBeUndefined();
  });

  it('a message the gateway sent while its take-back was unanswered does not return its text', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const outbox = new FakeOutbox();
    outbox.intercept = (kind) =>
      kind === 'take_back' ? { status: 502, body: { gateway: { code: 'outcome_unknown' } } } : undefined;
    const { store } = await withEvents(opened(), undefined, { outbox });
    await store.getState().send('1', 'hello');
    expect(await store.getState().takeBack('x1')).toBe(false);
    // The gateway sent it after all, so the listing no longer has it either.
    outbox.set('x1', { state: 'sent', outcome: 'turn' });
    outbox.intercept = () => undefined;
    await act(async () => {
      FakeSource.list().reconnect();
      await settle();
    });
    expect(store.getState().drafts['1']).toBeUndefined();
    expect(store.getState().outbox.messages['x1']).toBeUndefined();
    // The ask is settled by the refusal: a later listing does not ask again.
    await act(async () => {
      FakeSource.list().reconnect();
      await settle();
    });
    expect(outbox.of('take_back')).toHaveLength(2);
  });

  it('a message that goes while its take-back is unanswered never returns its text by itself', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const outbox = new FakeOutbox();
    outbox.intercept = (kind) =>
      kind === 'take_back' ? { status: 502, body: { gateway: { code: 'outcome_unknown' } } } : undefined;
    const { store } = await withEvents(opened(), undefined, { outbox });
    await store.getState().send('1', 'hello');
    expect(await store.getState().takeBack('x1')).toBe(false);
    // The message is sent after all, and this device hears so as an event:
    // the take-back is settled as impossible, not left to guess later.
    outbox.intercept = () => undefined;
    FakeSource.list().outbox(outbox.set('x1', { state: 'sending' }));
    expect(store.getState().outbox.messages['x1'].state).toBe('sending');
    outbox.set('x1', { state: 'sent', outcome: 'turn' });
    await act(async () => {
      FakeSource.list().reconnect();
      await settle();
    });
    expect(store.getState().drafts['1']).toBeUndefined();
    expect(outbox.of('take_back')).toHaveLength(1);
  });

  it('a hold an event lifted while a listing was out is not put back by its answer', async () => {
    const { store, outbox } = await withEvents(waitingSession());
    await store.getState().stop('1');
    expect(store.getState().outbox.holds['1']).toMatchObject({ stop: 'x2' });
    // A listing is asked for and does not answer yet.
    let release!: () => void;
    outbox.beforeList = () => new Promise<void>((resolve) => (release = resolve));
    await act(async () => {
      FakeSource.list().reconnect();
      await settle();
    });
    // The hold lifts meanwhile, as an event from another device.
    FakeSource.list().outbox({ hold: { session: '1', hold: null } });
    expect(store.getState().outbox.holds['1']).toBeUndefined();
    // The listing, read before the lift, still carries the hold: an event
    // newer than it wins, and the lifted hold is not put back.
    await act(async () => {
      release();
      await settle();
    });
    expect(store.getState().outbox.holds['1']).toBeUndefined();
    expect(store.getState().outboxRead).toEqual({ state: 'read' });
  });

  it('a pending message the gateway stored and is sending, whose take-back it refuses, becomes the gateway’s alone', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const outbox = new FakeOutbox();
    outbox.intercept = (kind) => {
      if (kind !== 'post') return undefined;
      // Stored and already sending, though the answer never came back.
      outbox.messages.set('x1', {
        id: 'x1',
        session: '1',
        text: 'hello',
        seq: 1,
        rev: 1,
        state: 'sending',
        as_turn: false,
        unsettled: false,
      });
      return { status: 502, body: { gateway: { code: 'outcome_unknown' } } };
    };
    const { store } = await withEvents(opened(), undefined, { outbox });
    expect(await store.getState().send('1', 'hello')).toBe(false);
    expect(store.getState().outbox.pending['x1']).toMatchObject({ maybeStored: true });
    outbox.intercept = () => undefined;
    // The gateway refuses the take-back outright: the message is going, so
    // it is no longer this device's to take back or repost.
    expect(await store.getState().takeBack('x1')).toBe(false);
    expect(store.getState().actions[actionKey.message('x1')]).toBeUndefined();
    expect(store.getState().outbox.pending['x1']).toBeUndefined();
    expect(store.getState().drafts['1']).toBeUndefined();
    await act(async () => {
      FakeSource.list().reconnect();
      await settle();
    });
    expect(store.getState().outbox.messages['x1']).toMatchObject({ state: 'sending' });
  });

  it('a post the gateway could not store yet is tried again shortly, without a reconnect', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    vi.useFakeTimers();
    const outbox = new FakeOutbox();
    outbox.intercept = () => ({ status: 503, body: { gateway: { code: 'store_unavailable' } } });
    const { store } = await withEvents(opened(), undefined, { outbox });
    expect(await store.getState().send('1', 'hello')).toBe(false);
    expect(outbox.of('post')).toHaveLength(1);
    // The gateway can store it now: the retry does not wait for a reconnect.
    outbox.intercept = () => undefined;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1_000);
    });
    expect(outbox.of('post')).toHaveLength(2);
    expect(store.getState().outbox.messages['x1']).toMatchObject({ state: 'waiting' });
    expect(store.getState().outbox.pending['x1']).toBeUndefined();
  });

  it('a message kept back by a stop is sent again when the owner asks', async () => {
    const { store, outbox } = await withEvents(waitingSession());
    await store.getState().send('1', 'hello');
    await store.getState().stop('1');
    // The gateway says the message is held back: an `outbox` event.
    FakeSource.list().outbox({ message: outbox.messages.get('x1')! });
    expect(store.getState().outbox.messages['x1'].state).toBe('kept');
    expect(await store.getState().sendKept('x1')).toBe(true);
    expect(outbox.of('send')).toEqual([{ kind: 'send', id: 'x1' }]);
    expect(store.getState().outbox.messages['x1'].state).toBe('waiting');
  });

  it('a stop holds the session and cancels the running turn', async () => {
    const { store, outbox } = await withEvents(waitingSession());
    expect(await store.getState().stop('1')).toBe(true);
    expect(outbox.of('stop')).toEqual([
      {
        kind: 'stop',
        body: {
          id: 'x2',
          session: '1',
          commands: [
            {
              id: 'x1',
              owner: 'o1',
              generation: 3,
              command: { method: 'turn.cancel', session: '1', turn: TURN_1 },
            },
          ],
        },
      },
    ]);
    expect(store.getState().outbox.holds['1']).toMatchObject({ session: '1', stop: 'x2', recorded: true });
    expect(store.getState().outbox.holds['1'].commands[0]).toMatchObject({
      answer: { answer: 'result', result: { answer: 'admitted' } },
    });
    expect(store.getState().actions[actionKey.stop('1')]).toBeUndefined();
  });

  it('a stop with no live turn still holds the session', async () => {
    const s = script();
    const { store, outbox } = await withEvents([
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'go')),
      s.ev('turn.ended', { turn: TURN_1, reason: 'completed' }),
    ]);
    expect(await store.getState().stop('1')).toBe(true);
    expect(outbox.of('stop')[0].body).toEqual({ id: 'x1', session: '1', commands: [] });
    expect(store.getState().outbox.holds['1']).toMatchObject({ stop: 'x1' });
  });

  it('"Stop everything" restarts the instance', async () => {
    const { store, outbox } = await withEvents(waitingSession());
    expect(await store.getState().stopEverything('1')).toBe(true);
    expect(outbox.of('stop')[0].body).toMatchObject({
      commands: [{ command: { method: 'session.restart', session: '1', instance: 1 } }],
    });
  });

  it('a stop whose command was not forwarded is completed by sending the same stop again', async () => {
    const outbox = new FakeOutbox();
    outbox.stopAnswer = () => ({ answer: 'none' });
    const { store } = await withEvents(waitingSession(), undefined, { outbox });
    await store.getState().stop('1');
    expect(store.getState().outbox.holds['1'].commands[0].answer).toEqual({ answer: 'none' });
    outbox.stopAnswer = stopAdmitted;
    expect(await store.getState().completeStop('1')).toBe(true);
    const stops = outbox.of('stop') as { body: { id: string; commands: unknown } }[];
    expect(stops).toHaveLength(2);
    expect(stops[1].body.id).toBe(stops[0].body.id);
    expect(stops[1].body.commands).toEqual(stops[0].body.commands);
    expect(store.getState().outbox.holds['1'].commands[0].answer).toMatchObject({
      answer: 'result',
      result: { answer: 'admitted' },
    });
  });

  it('a stop whose answer was lost is sent again, unchanged', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const outbox = new FakeOutbox();
    outbox.intercept = (kind) =>
      kind === 'stop' ? { status: 502, body: { gateway: { code: 'outcome_unknown' } } } : undefined;
    const { store } = await withEvents(waitingSession(), undefined, { outbox });
    expect(await store.getState().stop('1')).toBe(false);
    const key = actionKey.stop('1');
    expect(store.getState().actions[key]).toMatchObject({ state: 'uncertain', request: { kind: 'stop' } });
    const sent = outbox.of('stop')[0].body;
    outbox.intercept = () => undefined;
    expect(await store.getState().retry(key)).toBe(true);
    expect(outbox.of('stop')[1].body).toEqual(sent);
    expect(store.getState().actions[key]).toBeUndefined();
  });

  it('a stop while the gateway has no kernel says so and stops nothing', async () => {
    useSession.setState({ kernel: { state: 'unreachable', code: 'kernel_unreachable' } });
    const { store, outbox } = await withEvents(waitingSession());
    expect(await store.getState().stop('1')).toBe(false);
    expect(outbox.of('stop')).toEqual([]);
    expect(store.getState().actions[actionKey.stop('1')]).toEqual({
      state: 'refused',
      refusal: { source: 'gateway', code: 'kernel_unreachable' },
    });
  });

  it('a second stop while one is out sends nothing', async () => {
    const { store, outbox } = await withEvents(waitingSession());
    const first = store.getState().stop('1');
    expect(await store.getState().stop('1')).toBe(false);
    expect(await first).toBe(true);
    expect(outbox.of('stop')).toHaveLength(1);
  });

  it('lifts the hold', async () => {
    const { store, outbox } = await withEvents(waitingSession());
    await store.getState().stop('1');
    expect(await store.getState().liftHold('1')).toBe(true);
    expect(outbox.of('lift')).toEqual([{ kind: 'lift', id: '1' }]);
    expect(store.getState().outbox.holds['1']).toBeUndefined();
  });

  it('a login that expired while posting signs the device out', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const outbox = new FakeOutbox();
    outbox.intercept = (kind) =>
      kind === 'post' ? { status: 401, body: { gateway: { code: 'login_expired' } } } : undefined;
    const { store } = await withEvents(waitingSession(), undefined, { outbox });
    await store.getState().send('1', 'x');
    expect(useSession.getState().auth.state).toBe('signed_out');
  });

  it('a steer discarded goes again as a new message when the owner asks, and once', async () => {
    const s = script();
    const { store, outbox } = await withEvents([
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'go')),
      s.ev('turn.steer', {
        steer: STEER_1,
        turn: TURN_1,
        origin: 'owner',
        content_digest: 'x',
        content: { text: 'more' },
      }),
      s.ev('steer.discarded', { steer: STEER_1, turn: TURN_1, cause: 'stopped' }),
      s.ev('turn.ended', { turn: TURN_1, reason: 'cancelled' }),
    ]);
    expect(await store.getState().sendAgain('1', STEER_1)).toBe(true);
    expect(outbox.of('post')).toEqual([
      { kind: 'post', body: { id: sendAgainId('1', STEER_1), session: '1', text: 'more' } },
    ]);
    // Asked again: the gateway has it once, so nothing more is posted.
    expect(await store.getState().sendAgain('1', STEER_1)).toBe(false);
    expect(outbox.of('post')).toHaveLength(1);
  });

  it('a steer whose delivery stayed unknown goes again as a new message when the owner asks', async () => {
    const s = script();
    const { store, outbox } = await withEvents([
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'go')),
      s.ev('turn.steer', {
        steer: STEER_1,
        turn: TURN_1,
        origin: 'owner',
        content_digest: 'x',
        content: { text: 'more' },
      }),
      s.ev('steer.delivery_unknown', { steer: STEER_1, turn: TURN_1 }),
      s.ev('turn.ended', { turn: TURN_1, reason: 'cancelled' }),
    ]);
    expect(await store.getState().sendAgain('1', STEER_1)).toBe(true);
    expect(outbox.of('post')).toEqual([
      { kind: 'post', body: { id: sendAgainId('1', STEER_1), session: '1', text: 'more' } },
    ]);
  });

  it('a steer sent again and then taken back goes again under a fresh ID, and once', async () => {
    const s = script();
    const { store, outbox } = await withEvents([
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'go')),
      s.ev('turn.steer', {
        steer: STEER_1,
        turn: TURN_1,
        origin: 'owner',
        content_digest: 'x',
        content: { text: 'more' },
      }),
      s.ev('steer.discarded', { steer: STEER_1, turn: TURN_1, cause: 'stopped' }),
      s.ev('turn.ended', { turn: TURN_1, reason: 'cancelled' }),
    ]);
    expect(await store.getState().sendAgain('1', STEER_1)).toBe(true);
    // The resend was taken back: its ID is spent.
    FakeSource.list().outbox(outbox.set(sendAgainId('1', STEER_1), { state: 'taken_back' }));
    // Asked again: a fresh ID, not the spent one.
    expect(await store.getState().sendAgain('1', STEER_1)).toBe(true);
    expect(outbox.of('post')).toHaveLength(2);
    expect((outbox.of('post')[1].body as { id: string }).id).toBe(`${sendAgainId('1', STEER_1)}.2`);
    // And once under that one: the gateway has it, so nothing more is posted.
    expect(await store.getState().sendAgain('1', STEER_1)).toBe(false);
    expect(outbox.of('post')).toHaveLength(2);
  });

  it('a resend whose base ID another device spent, taken back there before this device knew, goes under the next ID', async () => {
    const s = script();
    const { store, outbox } = await withEvents([
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'go')),
      s.ev('turn.steer', {
        steer: STEER_1,
        turn: TURN_1,
        origin: 'owner',
        content_digest: 'x',
        content: { text: 'more' },
      }),
      s.ev('steer.discarded', { steer: STEER_1, turn: TURN_1, cause: 'stopped' }),
      s.ev('turn.ended', { turn: TURN_1, reason: 'cancelled' }),
    ]);
    // Another device asked first and its resend was taken back there; this
    // device never heard of either, so the spent base ID is learned only
    // from the post's answer.
    outbox.post({ id: sendAgainId('1', STEER_1), session: '1', text: 'more' });
    outbox.set(sendAgainId('1', STEER_1), { state: 'taken_back' });
    outbox.requests.length = 0;
    expect(await store.getState().sendAgain('1', STEER_1)).toBe(true);
    expect(outbox.of('post')).toHaveLength(2);
    expect((outbox.of('post')[0].body as { id: string }).id).toBe(sendAgainId('1', STEER_1));
    expect((outbox.of('post')[1].body as { id: string }).id).toBe(`${sendAgainId('1', STEER_1)}.2`);
    expect(store.getState().outbox.messages[sendAgainId('1', STEER_1)]).toMatchObject({
      state: 'taken_back',
    });
    expect(store.getState().outbox.messages[`${sendAgainId('1', STEER_1)}.2`]).toMatchObject({
      state: 'waiting',
    });
  });

  it('a post whose ID the gateway already used for other text is refused, and the message comes back to the composer', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const outbox = new FakeOutbox();
    // Another device used this ID for other text while this one was away.
    outbox.post({ id: 'x1', session: '1', text: 'different' });
    const { store } = await withEvents(opened(), undefined, { outbox });
    expect(await store.getState().send('1', 'hello')).toBe(false);
    expect(store.getState().outbox.pending['x1']).toMatchObject({
      retries: false,
      maybeStored: false,
      refusal: { source: 'gateway', code: 'id_reused' },
    });
    // It is this device's alone, so it comes back at once.
    expect(await store.getState().takeBack('x1')).toBe(true);
    expect(store.getState().drafts['1']).toBe('hello');
    expect(store.getState().outbox.pending['x1']).toBeUndefined();
  });

  it('a message kept back while its command’s answer was unknown is sent that same command again', async () => {
    const { store, outbox } = await withEvents(waitingSession());
    await store.getState().send('1', 'hello');
    // The gateway made a command for it and is sending it.
    FakeSource.list().outbox(
      outbox.set('x1', { state: 'sending', attempt: { params: { id: 'gw.x1.1' } } }),
    );
    await store.getState().stop('1');
    // The stop keeps it back, unsettled: it may already have been sent.
    FakeSource.list().outbox({ message: outbox.messages.get('x1')! });
    expect(store.getState().outbox.messages['x1']).toMatchObject({ state: 'kept', unsettled: true });
    // It cannot be taken back while it may already be on its way.
    expect(await store.getState().takeBack('x1')).toBe(false);
    expect(await store.getState().sendKept('x1')).toBe(true);
    const m = store.getState().outbox.messages['x1'];
    expect(m).toMatchObject({ state: 'sending', attempt: 'gw.x1.1', unsettled: false });
    expect(m.state === 'sending' && m.lost).toBeUndefined();
    expect('behind' in m).toBe(false);
  });

  it('a steer not delivered is left to the gateway, which sends it as the next turn', async () => {
    const s = script();
    const { store, outbox } = await withEvents([
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'go')),
      s.ev('turn.steer', {
        steer: STEER_1,
        turn: TURN_1,
        origin: 'owner',
        content_digest: 'x',
        content: { text: 'more' },
      }),
      s.ev('steer.not_delivered', { steer: STEER_1, turn: TURN_1 }),
      s.ev('turn.ended', { turn: TURN_1, reason: 'completed' }),
    ]);
    expect(await store.getState().sendAgain('1', STEER_1)).toBe(false);
    expect(outbox.of('post')).toEqual([]);
  });

  it('answers an approval with its operation and approval IDs', async () => {
    const { store, sent } = await withEvents(waitingSession());
    expect(await store.getState().approve('1', 'g1.1')).toBe(true);
    expect(await store.getState().reject('1', 'g1.1')).toBe(true);
    expect(sent).toMatchObject([
      { command: { method: 'op.approve', session: '1', op: 'g1.1', approval: '1' } },
      { command: { method: 'op.reject', session: '1', op: 'g1.1', approval: '1' } },
    ]);
  });

  it('an approval no longer waiting is not answered', async () => {
    const { store, sent } = await withEvents(waitingSession());
    expect(await store.getState().approve('1', 'g1.99')).toBe(false);
    expect(sent).toEqual([]);
    expect(store.getState().actions['op:1:g1.99']).toMatchObject({ state: 'refused' });
  });
});

describe('cursor order', () => {
  it('compares positions numerically', async () => {
    expect(isAfter('c1.10.0', 'c1.9.0')).toBe(true);
    expect(isAfter('c1.9.1', 'c1.9.0')).toBe(true);
    expect(isAfter('c1.9.0', 'c1.9.0')).toBe(false);
    expect(isAfter('c1.0.0', 'start')).toBe(true);
    expect(isAfter('c1.18446744073709551615.0', 'c1.18446744073709551614.9')).toBe(true);
    expect(isAfter('start', 'start')).toBe(false);
  });
});

type ReadAnswer = Awaited<ReturnType<Gateway['session']>>;

/** A gateway whose list is `views` at `cursor`, and whose session reads answer from `reads`. */
function listed(
  views: unknown[],
  cursor: string,
  reads: Record<string, ReadAnswer[]> = {},
  command?: CommandFn,
) {
  const asked: string[] = [];
  const t = setup(command, {
    sessions: async () => ({ ok: true, value: { cursor, value: views } }),
    session: async (id) => {
      asked.push(id);
      return (
        reads[id]?.shift() ?? { ok: false, refusal: { source: 'network', code: 'unreachable' } }
      );
    },
  });
  return { ...t, asked };
}

const readOf = (cursor: string, view: unknown): ReadAnswer => ({
  ok: true,
  value: { cursor, value: view },
});

describe('the list from sessions.list', () => {
  it('reads the sessions, then follows the events after the read, never from the start', async () => {
    const { store } = listed(
      [
        wireView('3', { name: 'Fix the build', name_source: 'first_input', last_input_at: 2_000 }),
        wireView('4', { state: 'closed' }),
        wireView('7', {
          awaiting_approval: true,
          turn: { turn: TURN_1, state: 'running' },
          name: 'Deploy',
          name_source: 'first_input',
          last_input_at: 5_000,
        }),
      ],
      'c1.40.0',
    );
    await follow(store);
    expect(FakeSource.opened.map((s) => s.url)).toEqual(['/api/events?after=c1.40.0']);
    const s = store.getState();
    expect(s.listed).toBe(true);
    expect(s.cursor).toBe('c1.40.0');
    expect(Object.keys(s.sessions).sort()).toEqual(['3', '4', '7']);
    expect(s.sessions['7'].view).toMatchObject({
      awaiting_approval: true,
      turn: { turn: TURN_1, state: 'running' },
      session_revision: 5,
    });
    expect(s.sessions['7'].name).toBe('Deploy');
    expect(s.sessions['7'].lastOwnerInputAt).toBe(5_000);
    expect(s.sessions['4'].view.state).toBe('closed');
  });

  it('a list it cannot read is a refusal, and nothing is followed', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const { store } = setup(undefined, {
      sessions: async () => ({ ok: false, refusal: { source: 'read', code: 'read_failed' } }),
    });
    await follow(store);
    expect(store.getState().stream).toEqual({
      state: 'refused',
      refusal: { source: 'read', code: 'read_failed' },
    });
    expect(FakeSource.opened).toEqual([]);
    // A malformed session is not guessed at.
    const odd = listed([{ session: '1' }], 'c1.1.0');
    await follow(odd.store);
    expect(odd.store.getState().stream).toMatchObject({
      state: 'refused',
      refusal: { source: 'network', code: 'unexpected_answer' },
    });
  });

  it('a list the gateway could not answer is read again after a wait', async () => {
    vi.useFakeTimers();
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    useSession.setState({ check: async () => {} });
    const answers: Awaited<ReturnType<Gateway['sessions']>>[] = [
      { ok: false, refusal: { source: 'gateway', code: 'kernel_unreachable' } },
      { ok: true, value: { cursor: 'c1.9.0', value: [] } },
    ];
    const { store } = setup(undefined, { sessions: async () => answers.shift()! });
    await follow(store);
    expect(store.getState().stream).toEqual({ state: 'reopening', inMs: 1000 });
    await act(async () => {
      vi.advanceTimersByTime(1000);
      await settle();
    });
    expect(FakeSource.latest().url).toBe('/api/events?after=c1.9.0');
    expect(store.getState().listed).toBe(true);
  });

  it('an event about an operation from before the read reads the session again', async () => {
    const s = script('7', 40, 5);
    const { store, asked } = listed(
      [wireView('7', { awaiting_approval: true, turn: { turn: TURN_1, state: 'running' } })],
      'c1.40.0',
      {
        '7': [
          readOf(
            'c1.41.0',
            wireView('7', { session_revision: 6, turn: { turn: TURN_1, state: 'running' } }),
          ),
        ],
      },
    );
    await follow(store);
    // The approval was raised before the list was read; this client never saw it.
    FakeSource.latest().send(
      s.ev('op.dispatching', { op: 'g1.9', policy_revision: 1, target: { instance: 1 } }),
    );
    // Until the read answers, the flag stays as read: the operation may still wait.
    expect(asked).toEqual(['7']);
    await settle();
    expect(store.getState().sessions['7'].view.awaiting_approval).toBe(false);
  });

  it('a read older than an event already folded changes nothing, and is tried once more', async () => {
    const s = script('7', 40, 5);
    const { store, asked } = listed([wireView('7', { awaiting_approval: true })], 'c1.40.0', {
      '7': [
        readOf('c1.40.0', wireView('7', { awaiting_approval: false })),
        readOf('c1.41.0', wireView('7', { awaiting_approval: false, session_revision: 6 })),
      ],
    });
    await follow(store);
    FakeSource.latest().send(s.ev('op.denied', { op: 'g1.9', reason: 'expired' }));
    await settle();
    expect(asked).toEqual(['7', '7']);
    expect(store.getState().sessions['7'].view).toMatchObject({
      awaiting_approval: false,
      session_revision: 6,
    });
  });

  it('a chat named by its number is read again once its first input arrives', async () => {
    const s = script('9', 40, 0);
    const { store, asked } = listed([], 'c1.40.0', {
      '9': [
        readOf(
          'c1.42.0',
          wireView('9', {
            session_revision: 2,
            name: 'Write the tests',
            name_source: 'first_input',
            last_input_at: 1_796_950_042_000,
          }),
        ),
      ],
    });
    await follow(store);
    FakeSource.latest().send(
      s.ev('session.opening', opening()),
      s.ev('turn.waiting', prompt(TURN_1, 'Write the tests\nplease')),
    );
    await settle();
    expect(asked).toEqual(['9']);
    expect(store.getState().sessions['9'].name).toBe('Write the tests');
    // Later inputs do not ask again.
    FakeSource.latest().send(s.ev('turn.started', prompt(TURN_1, 'Write the tests\nplease')));
    await settle();
    expect(asked).toEqual(['9']);
  });
});

describe('refusals and races of the reads', () => {
  it('a gateway fault that will not pass is shown, not retried', async () => {
    vi.useFakeTimers();
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    useSession.setState({ check: async () => {} });
    let asked = 0;
    const { store } = setup(undefined, {
      sessions: async () => {
        asked += 1;
        return { ok: false, refusal: { source: 'gateway', code: 'kernel_protocol' } };
      },
    });
    await follow(store);
    expect(store.getState().stream).toEqual({
      state: 'refused',
      refusal: { source: 'gateway', code: 'kernel_protocol' },
    });
    await act(async () => {
      vi.advanceTimersByTime(60_000);
      await settle();
    });
    expect(asked).toBe(1);
    expect(FakeSource.opened).toEqual([]);
  });

  it('a list read the login no longer covers signs the device out', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const { store } = setup(undefined, {
      sessions: async () => ({ ok: false, refusal: { source: 'gateway', code: 'login_expired' } }),
    });
    await follow(store);
    expect(useSession.getState().auth).toEqual({
      state: 'signed_out',
      reason: { source: 'gateway', code: 'login_expired' },
    });
  });

  it('a list read that answers after a newer one is not applied', async () => {
    const answers: ((v: Awaited<ReturnType<Gateway['sessions']>>) => void)[] = [];
    const { store } = setup(undefined, {
      sessions: () => new Promise((r) => answers.push(r)),
    });
    // StrictMode: follow, stop, follow again while the first read is out.
    const stop = store.getState().follow();
    stop();
    store.getState().follow();
    await settle();
    expect(answers).toHaveLength(2);
    answers[1]({ ok: true, value: { cursor: 'c1.9.0', value: [wireView('2')] } });
    await settle();
    answers[0]({ ok: true, value: { cursor: 'c1.5.0', value: [wireView('1')] } });
    await settle();
    expect(store.getState().cursor).toBe('c1.9.0');
    expect(Object.keys(store.getState().sessions)).toEqual(['2']);
    expect(FakeSource.opened.map((s) => s.url)).toEqual(['/api/events?after=c1.9.0']);
  });
});

describe('reading one session again', () => {
  it('a read that stays stale is kept needed, and the next event reads it again', async () => {
    const s = script('7', 40, 5);
    const stale = readOf('c1.40.0', wireView('7', { awaiting_approval: false }));
    const { store, asked } = listed([wireView('7', { awaiting_approval: true })], 'c1.40.0', {
      '7': [stale, stale, stale, readOf('c1.42.0', wireView('7', { session_revision: 7 }))],
    });
    await follow(store);
    FakeSource.latest().send(s.ev('op.denied', { op: 'g1.9', reason: 'expired' }));
    await settle();
    expect(asked).toHaveLength(3);
    expect(store.getState().sessions['7'].view.awaiting_approval).toBe(true);
    // Any later event for the session reads it again.
    FakeSource.latest().send(s.ev('session.mode_changed', { mode: 'auto', policy_revision: 2 }));
    await settle();
    expect(asked).toHaveLength(4);
    expect(store.getState().sessions['7'].view).toMatchObject({
      awaiting_approval: false,
      session_revision: 7,
    });
  });

  it('reads still needed are tried again when the list stream opens again', async () => {
    vi.useFakeTimers();
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    useSession.setState({ check: async () => {} });
    const s = script('7', 40, 5);
    const down = { ok: false as const, refusal: { source: 'network' as const, code: 'unreachable' as const } };
    const { store, asked } = listed([wireView('7', { awaiting_approval: true })], 'c1.40.0', {
      '7': [down, down, down, readOf('c1.41.0', wireView('7', { session_revision: 6 }))],
    });
    await follow(store);
    FakeSource.latest().send(s.ev('op.denied', { op: 'g1.9', reason: 'expired' }));
    await act(async () => {
      await settle();
      vi.advanceTimersByTime(1000);
      await settle();
      vi.advanceTimersByTime(2000);
      await settle();
    });
    expect(asked).toHaveLength(3);
    expect(store.getState().sessions['7'].view.awaiting_approval).toBe(true);
    await act(async () => {
      FakeSource.latest().closeFromServer();
      await settle();
      vi.advanceTimersByTime(1000);
      await settle();
    });
    expect(asked).toHaveLength(4);
    expect(store.getState().sessions['7'].view.awaiting_approval).toBe(false);
  });

  it('a session read refused for good is not asked again', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const s = script('7', 40, 5);
    const { store, asked } = listed([wireView('7', { awaiting_approval: true })], 'c1.40.0', {
      '7': [{ ok: false, refusal: { source: 'read', code: 'forbidden' } }],
    });
    await follow(store);
    FakeSource.latest().send(s.ev('op.denied', { op: 'g1.9', reason: 'expired' }));
    await settle();
    FakeSource.latest().send(s.ev('session.mode_changed', { mode: 'auto', policy_revision: 2 }));
    await settle();
    expect(asked).toEqual(['7']);
  });

  it("a read the gateway's index is not ready for is tried again shortly", async () => {
    vi.useFakeTimers();
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const s = script('9', 40, 0);
    const { store, asked } = listed([], 'c1.40.0', {
      '9': [
        { ok: false, refusal: { source: 'gateway', code: 'index_behind' } },
        readOf('c1.42.0', wireView('9', { name: 'Ship it', name_source: 'first_input' })),
      ],
    });
    await follow(store);
    FakeSource.latest().send(
      s.ev('session.opening', opening()),
      s.ev('turn.waiting', prompt(TURN_1, 'Ship it')),
    );
    await settle();
    expect(asked).toEqual(['9']);
    await act(async () => {
      vi.advanceTimersByTime(1000);
      await settle();
    });
    expect(asked).toEqual(['9', '9']);
    expect(store.getState().sessions['9'].name).toBe('Ship it');
  });

  it('a first input with no text on any line does not use up the ask for a name', async () => {
    const s = script('9', 40, 0);
    const { store, asked } = listed([], 'c1.40.0', {
      '9': [readOf('c1.43.0', wireView('9', { name: 'Real words', name_source: 'first_input' }))],
    });
    await follow(store);
    FakeSource.latest().send(
      s.ev('session.opening', opening()),
      s.ev('turn.waiting', prompt(TURN_1, '  \n\n ')),
    );
    await settle();
    expect(asked).toEqual([]);
    FakeSource.latest().send(s.ev('turn.waiting', prompt(TURN_2, 'Real words')));
    await settle();
    expect(asked).toEqual(['9']);
    expect(store.getState().sessions['9'].name).toBe('Real words');
  });
});

describe('an open chat', () => {
  it("follows its own session's events from the start, and resumes where it stopped", async () => {
    const { store } = listed([wireView('1')], 'c1.40.0');
    await follow(store);
    const stop = store.getState().openChat('1');
    await settle();
    expect(FakeSource.latest().url).toBe('/api/events?after=start&session=1');
    const events = waitingSession();
    FakeSource.latest().send(...events);
    const t = store.getState().transcripts['1'];
    expect(t.stream).toEqual({ state: 'live' });
    expect(t.chats.sessions['1'].items.map((i) => i.kind)).toEqual(['input', 'content', 'op']);
    // The list's own copy is untouched by the chat's stream.
    expect(store.getState().sessions['1'].items).toEqual([]);
    stop();
    store.getState().openChat('1');
    await settle();
    expect(FakeSource.latest().url).toBe('/api/events?after=c1.6.0&session=1');
  });

  it("answers an approval from the chat's own rows", async () => {
    const { store, sent } = listed([wireView('1', { awaiting_approval: true })], 'c1.40.0');
    await follow(store);
    store.getState().openChat('1');
    await settle();
    FakeSource.latest().send(...waitingSession());
    expect(await store.getState().approve('1', 'g1.1')).toBe(true);
    expect(sent).toMatchObject([
      { command: { method: 'op.approve', session: '1', op: 'g1.1', approval: '1' } },
    ]);
  });

  it('a session the kernel does not know ends its stream with the refusal', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const { store } = listed([], 'c1.40.0');
    await follow(store);
    store.getState().openChat('99');
    await settle();
    FakeSource.latest().emit('refused', JSON.stringify({ code: 'unknown_session' }));
    expect(store.getState().transcripts['99'].stream).toEqual({
      state: 'refused',
      refusal: { source: 'read', code: 'unknown_session' },
    });
  });
});

describe('what a change of mode names', () => {
  const modeSent = () => {
    const sent: CommandEnvelope['command'][] = [];
    const command: CommandFn = async (envelope) => {
      sent.push((envelope as CommandEnvelope).command);
      return { ok: true, value: { answer: 'admitted', receipt: {} } };
    };
    return { sent, command };
  };

  it('names the policy revision of the mode shown, which a turn does not move', async () => {
    const { sent, command } = modeSent();
    const s = script('7', 40, 5);
    const { store, asked } = listed(
      [wireView('7', { policy_revision: 4, mode: 'auto' })],
      'c1.40.0',
      {},
      command,
    );
    await follow(store);
    FakeSource.latest().send(
      s.ev('turn.waiting', prompt(TURN_1, 'Go')),
      s.ev('turn.started', prompt(TURN_1, 'Go')),
    );
    await settle();
    expect(store.getState().sessions['7'].view.session_revision).toBe(7);
    asked.length = 0;
    expect(await store.getState().setMode('7', 'ask')).toBe(true);
    expect(sent).toEqual([
      { method: 'session.set_mode', session: '7', expect_policy: 4, mode: 'ask' },
    ]);
    expect(asked).toEqual([]);

    // Each policy change carries the new one.
    FakeSource.latest().send(
      s.ev('session.mode_changed', { mode: 'ask', policy_revision: 5 }),
      s.ev('session.overrides_changed', { tools: ['search'], policy_revision: 6 }),
    );
    await settle();
    await store.getState().setMode('7', 'agent');
    expect(sent[1]).toMatchObject({ expect_policy: 6, mode: 'agent' });
  });

  it('reads the session first when a revocation moved it without saying to what', async () => {
    const { sent, command } = modeSent();
    const s = script('7', 40, 5);
    const { store, asked } = listed(
      [wireView('7')],
      'c1.40.0',
      { '7': [readOf('c1.41.0', wireView('7', { policy_revision: 2 }))] },
      command,
    );
    await follow(store);
    FakeSource.latest().send(s.ev('grant.revoked', { cause: 'owner' }));
    await settle();
    expect(store.getState().sessions['7'].view.policy_revision).toBeUndefined();
    expect(await store.getState().setMode('7', 'ask')).toBe(true);
    expect(asked).toEqual(['7']);
    expect(sent).toEqual([
      { method: 'session.set_mode', session: '7', expect_policy: 2, mode: 'ask' },
    ]);
  });

  it('sends nothing when that read shows another mode than the screen, or fails', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const { sent, command } = modeSent();
    const s = script('7', 40, 5);
    const { store } = listed(
      [wireView('7')],
      'c1.40.0',
      { '7': [readOf('c1.42.0', wireView('7', { mode: 'ask', policy_revision: 3 }))] },
      command,
    );
    await follow(store);
    FakeSource.latest().send(s.ev('grant.revoked', { cause: 'owner' }));
    await settle();
    const refusal = () => {
      const a = store.getState().actions[actionKey.mode('7')];
      return a?.state === 'refused' ? a.refusal : undefined;
    };
    // The screen showed Agent; the kernel is in Ask, set from elsewhere.
    expect(await store.getState().setMode('7', 'auto')).toBe(false);
    expect(refusal()).toEqual({ source: 'command', code: 'stale' });
    // The next read is not answered.
    expect(await store.getState().setMode('7', 'auto')).toBe(false);
    expect(refusal()).toEqual({ source: 'network', code: 'unreachable' });
    expect(sent).toEqual([]);
  });
});

describe('what a change of the allowed tools names', () => {
  const GONE = { ok: false, refusal: { source: 'network', code: 'unreachable' } } as const;
  const toolsSent = (sent: unknown[]) => sent.map((e) => (e as CommandEnvelope).command);

  it('takes one tool off the list the gateway read, at the revision of that read', async () => {
    const { store, sent, asked } = listed(
      [wireView('7', { policy_revision: 4, overrides: ['gws_run', 'note_add'] })],
      'c1.40.0',
    );
    await follow(store);
    expect(await store.getState().takeBackTool('7', 'gws_run')).toBe(true);
    expect(toolsSent(sent)).toEqual([
      { method: 'session.set_overrides', session: '7', expect_policy: 4, tools: ['note_add'] },
    ]);
    expect(asked).toEqual([]);
  });

  it('reads the session first where the list is not known, and never takes that for none', async () => {
    const read = wireView('7', { policy_revision: 6, overrides: ['gws_run', 'note_add'] });
    const { store, sent, asked } = listed([wireView('7')], 'c1.40.0', { '7': [readOf('c1.41.0', read)] });
    await follow(store);
    expect(store.getState().sessions['7'].view.overrides).toBeUndefined();
    expect(await store.getState().takeBackTool('7', 'note_add')).toBe(true);
    expect(asked).toEqual(['7']);
    expect(toolsSent(sent)).toMatchObject([{ expect_policy: 6, tools: ['gws_run'] }]);
  });

  it('sends nothing when the list stays unknown, and says so', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const { store, sent } = listed([wireView('7')], 'c1.40.0', {
      '7': [GONE, readOf('c1.41.0', wireView('7')), readOf('c1.41.0', wireView('7', { overrides: ['gws_run', 3] }))],
    });
    await follow(store);
    for (const code of ['unreachable', 'unexpected_answer', 'unexpected_answer']) {
      expect(await store.getState().takeBackTool('7', 'gws_run')).toBe(false);
      expect(store.getState().actions[actionKey.tools('7')]).toMatchObject({
        state: 'refused',
        refusal: { source: 'network', code },
      });
    }
    expect(sent).toEqual([]);
  });

  it('a tool gone from the list already needs no command', async () => {
    const { store, sent } = listed([wireView('7', { overrides: [] })], 'c1.40.0');
    await follow(store);
    expect(await store.getState().takeBackTool('7', 'gws_run')).toBe(true);
    expect(sent).toEqual([]);
  });

  it('a list another device already changed so is as good: the request is then approved', async () => {
    const answers: Result<unknown>[] = [{ ok: true, value: { answer: 'no_effect' } }, admitted];
    const { store, sent } = listed([wireView('1')], 'c1.40.0', {}, async () => answers.shift() ?? GONE);
    await follow(store);
    store.getState().openChat('1');
    await settle();
    const s = script();
    FakeSource.latest().send(...waitingSession(s), s.ev('session.overrides_changed', { tools: [], policy_revision: 2 }));
    expect(await store.getState().allowInChat('1', 'g1.1')).toBe(true);
    expect(toolsSent(sent).map((c) => c.method)).toEqual(['session.set_overrides', 'op.approve']);
    expect(store.getState().actions[actionKey.op('1', 'g1.1')]).toBeUndefined();
  });

  it('a request that is gone allows nothing', async () => {
    const { store, sent } = listed([wireView('1', { overrides: [] })], 'c1.40.0');
    await follow(store);
    store.getState().openChat('1');
    await settle();
    const s = script();
    FakeSource.latest().send(...waitingSession(s), s.ev('op.denied', { op: 'g1.1', reason: 'expired' }));
    expect(await store.getState().allowInChat('1', 'g1.1')).toBe(false);
    expect(sent).toEqual([]);
  });
});
