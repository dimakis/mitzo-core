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
  TURN_2,
  waitingSession,
  wireView,
} from './test-fixtures';

const signedIn = { state: 'signed_in', device: 'iPhone', expiresAt: 1 } as const;
const connected = { state: 'connected', owner: 'o1', generation: 3 } as const;

type CommandFn = Gateway['command'];

function setup(
  command: CommandFn = async () => admitted,
  deps: Partial<ChatDeps> & Partial<Pick<Gateway, 'sessions' | 'session'>> = {},
) {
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
    sessions: deps.sessions ?? (async () => ({ ok: true, value: { cursor: 'start', value: [] } })),
    session: deps.session ?? (async () => ({ ok: false, refusal: { source: 'network', code: 'unreachable' } })),
    registerPush: async () => ({ ok: true, value: null }),
    needsYou: async () => ({ ok: false, refusal: { source: 'network', code: 'unreachable' } }),
    dismissNeedsYou: async () => ({ ok: false, refusal: { source: 'network', code: 'unreachable' } }),
  };
  const { sessions: _s, session: _r, ...rest } = deps;
  const store = createChatStore({
    gateway,
    factory: (url) => new FakeSource(url),
    schedule: (f) => f(),
    newId: () => `x${++n}`,
    ...rest,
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
async function withEvents(events: ReturnType<typeof waitingSession>, command?: CommandFn) {
  const t = setup(command);
  await follow(t.store);
  FakeSource.latest().send(...events);
  return t;
}

describe("the owner's commands", () => {
  it('sends a new turn to an idle session, naming its revision', async () => {
    const s = script();
    const { store, sent } = await withEvents([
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
    const { store, sent } = await withEvents([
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
    const { store, sent } = await withEvents([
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
    const { store } = await withEvents(waitingSession(), async () => ({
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
    const { store, sent } = await withEvents(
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
    const { store } = await withEvents(waitingSession(), async () => ({
      ok: false,
      refusal: { source: 'gateway', code: 'login_expired' },
    }));
    await store.getState().send('1', 'x');
    expect(useSession.getState().auth.state).toBe('signed_out');
  });

  it('sends nothing while the gateway has no kernel, and says so', async () => {
    useSession.setState({ kernel: { state: 'unreachable', code: 'kernel_unreachable' } });
    const { store, sent } = await withEvents(waitingSession());
    expect(await store.getState().send('1', 'x')).toBe(false);
    expect(sent).toEqual([]);
    expect(store.getState().actions['compose:1']).toEqual({
      state: 'refused',
      refusal: { source: 'gateway', code: 'kernel_unreachable' },
    });
  });

  it("cancels the current turn by its ID; a turn that already ended says so", async () => {
    const answers: Result<unknown>[] = [admitted, { ok: true, value: { answer: 'no_effect' } }];
    const { store, sent } = await withEvents(waitingSession(), async () => answers.shift()!);
    expect(await store.getState().cancel('1')).toBe(true);
    expect(sent[0]).toMatchObject({ command: { method: 'turn.cancel', session: '1', turn: TURN_1 } });
    expect(await store.getState().cancel('1')).toBe(false);
    expect(store.getState().actions['cancel:1']).toEqual({ state: 'no_effect' });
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

  it('a second tap while a command is out sends nothing', async () => {
    let answer: (r: Result<unknown>) => void = () => {};
    const s = script();
    const { store, sent } = await withEvents(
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
    const { store, sent } = await withEvents([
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
    const { store, sent } = await withEvents(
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
