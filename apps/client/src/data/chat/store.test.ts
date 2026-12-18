import { act } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Gateway, Result } from '../gateway';
import { useSession } from '../store';
import { createChatStore, isAfter, type ChatDeps } from './store';
import {
  FakeSource,
  opening,
  prompt,
  script,
  STEER_1,
  TURN_1,
  waitingSession,
} from './test-fixtures';

const signedIn = { state: 'signed_in', device: 'iPhone', expiresAt: 1 } as const;
const connected = { state: 'connected', owner: 'o1', generation: 3 } as const;

type CommandFn = Gateway['command'];

function setup(command: CommandFn = async () => admitted, deps: Partial<ChatDeps> = {}) {
  let n = 0;
  const sent: unknown[] = [];
  const gateway: Gateway = {
    signIn: async () => ({ ok: false, refusal: { source: 'network', code: 'unreachable' } }),
    signOut: async () => ({ ok: true, value: null }),
    me: async () => ({ ok: false, refusal: { source: 'network', code: 'unreachable' } }),
    async command(envelope) {
      sent.push(envelope);
      return command(envelope);
    },
    registerPush: async () => ({ ok: true, value: null }),
    needsYou: async () => ({ ok: false, refusal: { source: 'network', code: 'unreachable' } }),
  };
  const store = createChatStore({
    gateway,
    factory: (url) => new FakeSource(url),
    schedule: (f) => f(),
    newId: () => `x${++n}`,
    ...deps,
  });
  return { store, sent };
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

describe('following the kernel', () => {
  it('reads the log from the start and folds it into the chats', () => {
    const { store } = setup();
    store.getState().follow();
    expect(FakeSource.latest().url).toBe('/api/events?after=start');
    FakeSource.latest().send(...waitingSession());
    expect(store.getState().cursor).toBe('c1.6.0');
    expect(store.getState().sessions['1'].view.awaiting_approval).toBe(true);
  });

  it('folds a burst of events in one update', () => {
    const flushes: (() => void)[] = [];
    const { store } = setup(undefined, { schedule: (f) => flushes.push(f) });
    const listener = vi.fn();
    store.subscribe(listener);
    store.getState().follow();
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
    store.getState().follow();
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
    whole.getState().follow();
    FakeSource.latest().send(...events);
    const expected = whole.getState().sessions;

    const { store } = setup();
    store.getState().follow();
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

  it("keeps the kernel's read refusal as the stream's state, and does not reopen", () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const { store } = setup();
    store.getState().follow();
    FakeSource.latest().emit('refused', JSON.stringify({ code: 'history_rotated' }));
    expect(store.getState().stream).toEqual({
      state: 'refused',
      refusal: { source: 'read', code: 'history_rotated' },
    });
    expect(useSession.getState().kernel).toEqual(connected);
    expect(FakeSource.opened).toHaveLength(1);
  });

  it('a login that ended on the stream signs the device out', () => {
    const { store } = setup();
    store.getState().follow();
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
    store.getState().follow();
    await act(async () => {
      FakeSource.latest().closeFromServer();
      await Promise.resolve();
    });
    await act(async () => {
      vi.advanceTimersByTime(60_000);
    });
    expect(FakeSource.opened).toHaveLength(1);
  });

  it('stopping closes the stream; following again resumes from the cursor', () => {
    const { store } = setup();
    const stop = store.getState().follow();
    FakeSource.latest().send(...waitingSession().slice(0, 2));
    stop();
    expect(FakeSource.latest().readyState).toBe(2);
    store.getState().follow();
    expect(FakeSource.latest().url).toBe('/api/events?after=c1.2.0');
  });

  it('passes the gateway status to the session store', () => {
    const { store } = setup();
    store.getState().follow();
    FakeSource.latest().emit('status', JSON.stringify({ state: 'unreachable', code: 'kernel_unreachable' }));
    expect(useSession.getState().kernel).toEqual({ state: 'unreachable', code: 'kernel_unreachable' });
  });
});

/** A store that has read `events`. */
function withEvents(events: ReturnType<typeof waitingSession>, command?: CommandFn) {
  const t = setup(command);
  t.store.getState().follow();
  FakeSource.latest().send(...events);
  return t;
}

describe("the owner's commands", () => {
  it('sends a new turn to an idle session, naming its revision', async () => {
    const s = script();
    const { store, sent } = withEvents([
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
    ]);
    expect(await store.getState().send('1', 'hello')).toBe(true);
    expect(sent).toEqual([
      {
        id: 'x1',
        owner: 'o1',
        generation: 3,
        command: { method: 'turn.submit', session: '1', expect: 2, prompt: 'hello' },
      },
    ]);
    expect(store.getState().actions).toEqual({});
  });

  it('steers a running turn, naming the turn and the instance', async () => {
    const s = script();
    const { store, sent } = withEvents([
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'go')),
    ]);
    await store.getState().send('1', 'also');
    expect(sent[0]).toMatchObject({
      command: { method: 'turn.steer', session: '1', turn: TURN_1, instance: 1, text: 'also' },
    });
  });

  it('while a steer is pending, a message goes as a turn and the kernel decides', async () => {
    const s = script();
    const { store, sent } = withEvents([
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'go')),
      s.ev('turn.steer', { steer: STEER_1, turn: TURN_1, origin: 'owner', content_digest: 'x' }),
    ]);
    await store.getState().send('1', 'third');
    expect(sent[0]).toMatchObject({ command: { method: 'turn.submit', expect: 4 } });
  });

  it("shows the kernel's refusal and keeps nothing to resend", async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const { store } = withEvents(waitingSession(), async () => ({
      ok: false,
      refusal: { source: 'command', code: 'stale' },
    }));
    expect(await store.getState().send('1', 'x')).toBe(false);
    expect(store.getState().actions['compose:1']).toEqual({
      state: 'refused',
      refusal: { source: 'command', code: 'stale' },
    });
  });

  it('a lost answer is uncertain, and sending again uses the same command ID', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const answers: Result<unknown>[] = [
      { ok: false, refusal: { source: 'gateway', code: 'outcome_unknown' } },
      { ok: false, refusal: { source: 'network', code: 'unreachable' } },
      { ok: true, value: { answer: 'duplicate', receipt: {} } },
    ];
    const s = script();
    const { store, sent } = withEvents(
      [s.ev('session.opening', opening()), s.ev('session.open', { instance: 1 })],
      async () => answers.shift()!,
    );
    expect(await store.getState().send('1', 'hello')).toBe(false);
    expect(store.getState().actions['compose:1']).toMatchObject({ state: 'uncertain' });
    // The same text from the composer goes with the same ID.
    expect(await store.getState().send('1', 'hello')).toBe(false);
    expect(await store.getState().retry('compose:1')).toBe(true);
    expect(sent.map((e) => (e as { id: string }).id)).toEqual(['x1', 'x1', 'x1']);
    expect(store.getState().actions).toEqual({});
  });

  it('a login that expired while sending signs the device out', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const { store } = withEvents(waitingSession(), async () => ({
      ok: false,
      refusal: { source: 'gateway', code: 'login_expired' },
    }));
    await store.getState().send('1', 'x');
    expect(useSession.getState().auth.state).toBe('signed_out');
  });

  it('sends nothing while the gateway has no kernel, and says so', async () => {
    useSession.setState({ kernel: { state: 'unreachable', code: 'kernel_unreachable' } });
    const { store, sent } = withEvents(waitingSession());
    expect(await store.getState().send('1', 'x')).toBe(false);
    expect(sent).toEqual([]);
    expect(store.getState().actions['compose:1']).toEqual({
      state: 'refused',
      refusal: { source: 'gateway', code: 'kernel_unreachable' },
    });
  });

  it("cancels the current turn by its ID; a turn that already ended says so", async () => {
    const answers: Result<unknown>[] = [admitted, { ok: true, value: { answer: 'no_effect' } }];
    const { store, sent } = withEvents(waitingSession(), async () => answers.shift()!);
    expect(await store.getState().cancel('1')).toBe(true);
    expect(sent[0]).toMatchObject({ command: { method: 'turn.cancel', session: '1', turn: TURN_1 } });
    expect(await store.getState().cancel('1')).toBe(false);
    expect(store.getState().actions['cancel:1']).toEqual({ state: 'no_effect' });
  });

  it('answers an approval with its operation and approval IDs', async () => {
    const { store, sent } = withEvents(waitingSession());
    expect(await store.getState().approve('1', 'g1.1')).toBe(true);
    expect(await store.getState().reject('1', 'g1.1')).toBe(true);
    expect(sent).toMatchObject([
      { command: { method: 'op.approve', session: '1', op: 'g1.1', approval: '1' } },
      { command: { method: 'op.reject', session: '1', op: 'g1.1', approval: '1' } },
    ]);
  });

  it('a second tap while a command is out sends nothing', async () => {
    let answer: (r: Result<unknown>) => void = () => {};
    const s = script();
    const { store, sent } = withEvents(
      [s.ev('session.opening', opening()), s.ev('session.open', { instance: 1 })],
      () => new Promise((r) => (answer = r)),
    );
    const first = store.getState().send('1', 'hello');
    expect(await store.getState().send('1', 'hello')).toBe(false);
    answer(admitted);
    expect(await first).toBe(true);
    expect(sent).toHaveLength(1);
  });

  it('a steer that was not delivered is sent again once, as a new message, when the owner asks', async () => {
    const s = script();
    const { store, sent } = withEvents([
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
    expect(sent).toEqual([]);
    expect(await store.getState().resendSteer('1', STEER_1)).toBe(true);
    expect(await store.getState().resendSteer('1', STEER_1)).toBe(false);
    expect(sent).toMatchObject([{ command: { method: 'turn.submit', prompt: 'more' } }]);
    expect(store.getState().resentSteers).toEqual({ [`steer:1:${STEER_1}`]: true });
  });

  it('a resent steer whose answer was lost, retried and admitted, is offered no more', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const answers: Result<unknown>[] = [
      { ok: false, refusal: { source: 'gateway', code: 'outcome_unknown' } },
      admitted,
    ];
    const s = script();
    const { store, sent } = withEvents(
      [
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
      ],
      async () => answers.shift()!,
    );
    const key = `steer:1:${STEER_1}`;
    expect(await store.getState().resendSteer('1', STEER_1)).toBe(false);
    expect(store.getState().actions[key]).toMatchObject({ state: 'uncertain' });
    expect(await store.getState().retry(key)).toBe(true);
    expect(store.getState().resentSteers[key]).toBe(true);
    expect(await store.getState().resendSteer('1', STEER_1)).toBe(false);
    expect(sent.map((e) => (e as { id: string }).id)).toEqual(['x1', 'x1']);
  });

  it('an approval no longer waiting is not answered', async () => {
    const { store, sent } = withEvents(waitingSession());
    expect(await store.getState().approve('1', 'g1.99')).toBe(false);
    expect(sent).toEqual([]);
    expect(store.getState().actions['op:1:g1.99']).toMatchObject({ state: 'refused' });
  });
});

describe('cursor order', () => {
  it('compares positions numerically', () => {
    expect(isAfter('c1.10.0', 'c1.9.0')).toBe(true);
    expect(isAfter('c1.9.1', 'c1.9.0')).toBe(true);
    expect(isAfter('c1.9.0', 'c1.9.0')).toBe(false);
    expect(isAfter('c1.0.0', 'start')).toBe(true);
    expect(isAfter('c1.18446744073709551615.0', 'c1.18446744073709551614.9')).toBe(true);
  });
});
