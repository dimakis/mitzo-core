import { describe, expect, it } from 'vitest';
import {
  applyEvent,
  applyEvents,
  chatName,
  EMPTY_CHATS,
  pendingApprovals,
  wouldSteer,
  type Chats,
} from './model';
import {
  asEvent,
  assistant,
  opening,
  prompt,
  proposed,
  script,
  STEER_1,
  TURN_1,
  TURN_2,
  waitingSession,
  type Wire,
} from './test-fixtures';

const fold = (events: Wire[], from: Chats = EMPTY_CHATS) =>
  events.reduce((c, w) => applyEvent(c, asEvent(w)), from);

describe('the chat fold', () => {
  it('a relaunch (a new instance of the same session) keeps the chat, its name and transcript', () => {
    const s = script();
    const before = fold([
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'First words')),
      s.ev('turn.content', assistant(TURN_1, 'reply')),
      s.ev('turn.ended', { turn: TURN_1, reason: 'completed' }),
      s.ev('session.stopping', { cause: 'restart' }),
      s.ev('session.quiesced', { reboot: false }),
    ]);
    // Writing to the stopped chat: the turn waits and the kernel launches again.
    const after = fold(
      [
        s.ev('turn.waiting', prompt(TURN_2, 'Second words')),
        s.ev('session.opening', { ...opening('auto'), instance: 2, start_kind: 'resume' }),
      ],
      before,
    );
    const session = after.sessions['1'];
    expect(chatName(session)).toBe('First words');
    expect(session.lastOwnerInputAt).toBeGreaterThan(before.sessions['1'].lastOwnerInputAt);
    expect(session.items.slice(0, before.sessions['1'].items.length)).toEqual(
      before.sessions['1'].items,
    );
    expect(session.items.slice(-2)).toMatchObject([
      { kind: 'input', turn: TURN_2, text: 'Second words', started: false },
      { kind: 'notice', type: 'session.opening' },
    ]);
    expect(session.view).toMatchObject({
      state: 'opening',
      instance: 2,
      mode: 'auto',
      turn: { turn: TURN_2, state: 'waiting' },
    });
    const opened = applyEvent(after, asEvent(s.ev('session.open', { instance: 2 })));
    expect(opened.sessions['1'].view.state).toBe('open');
  });

  it('a relaunch keeps an approval still waiting', () => {
    const s = script();
    const session = fold([
      ...waitingSession(s),
      s.ev('session.opening', { ...opening(), instance: 2 }),
    ]).sessions['1'];
    expect(pendingApprovals(session)).toHaveLength(1);
    expect(session.view.awaiting_approval).toBe(true);
  });

  it('folding a burst at once gives what folding it one by one gives, and changes no earlier state', () => {
    const s = script();
    const events = [
      ...waitingSession(s),
      s.ev('op.outcome_unknown', { op: 'g1.1', reason: 'kernel_restart', locality: 'local' }),
      s.ev('turn.content', assistant(TURN_1, 'more')),
    ];
    const start = fold(events.slice(0, 2));
    const snapshot = structuredClone(start);
    const atOnce = applyEvents(start, events.slice(2).map(asEvent));
    expect(atOnce).toEqual(fold(events.slice(2), start));
    expect(start).toEqual(snapshot);
    expect(atOnce.sessions['1'].view).toMatchObject({
      awaiting_approval: false,
      outcome_unknown: true,
    });
  });

  it("reads a session's view, name and transcript from its events", () => {
    const chats = fold(waitingSession());
    const s = chats.sessions['1'];
    expect(chats.cursor).toBe('c1.6.0');
    expect(s.view).toEqual({
      session: '1',
      state: 'open',
      session_revision: 6,
      instance: 1,
      turn: { turn: TURN_1, state: 'running' },
      steer_pending: false,
      mode: 'agent',
      awaiting_approval: true,
      outcome_unknown: false,
    });
    expect(chatName(s)).toBe('List the files');
    expect(s.items.map((i) => i.kind)).toEqual(['input', 'content', 'op']);
    const [approval] = pendingApprovals(s);
    expect(approval).toMatchObject({
      op: 'g1.1',
      tool: 'Bash',
      arguments: { command: 'ls -la' },
      approval: { id: '1', expiresAt: 1_797_000_000_000 },
    });
  });

  it('an answer from any device clears the approval on the next event', () => {
    const s = script();
    const events = waitingSession(s);
    const chats = fold([
      ...events,
      s.ev('op.dispatching', { op: 'g1.1', policy_revision: 1, target: { instance: 1 }, approval: '1' }),
      s.ev('op.completed', {
        op: 'g1.1',
        result: { digest: events[0].data.launch_digest, length: 3, truncated: false },
        content: { result: 'a.txt' },
      }),
    ]);
    const session = chats.sessions['1'];
    expect(pendingApprovals(session)).toEqual([]);
    expect(session.view.awaiting_approval).toBe(false);
    expect(session.items[2]).toMatchObject({ kind: 'op', status: 'completed', result: 'a.txt' });
    expect(session.items[2]).not.toHaveProperty('approval');
  });

  it('an expired approval is denied by the kernel and says so', () => {
    const s = script();
    const events = waitingSession(s);
    const session = fold([...events, s.ev('op.denied', { op: 'g1.1', reason: 'expired' })])
      .sessions['1'];
    expect(session.items[2]).toMatchObject({ status: 'denied', reason: 'expired' });
    expect(session.view.awaiting_approval).toBe(false);
  });

  it('keeps every part an event did not touch, so unchanged rows do not re-render', () => {
    const s = script();
    const before = fold([
      s.ev('session.opening', opening()),
      s.ev('session.opening', opening(), '2'),
      s.ev('turn.started', prompt(TURN_1, 'hello')),
    ]);
    const after = applyEvent(before, asEvent(s.ev('turn.content', assistant(TURN_1, 'hi')))) ;
    expect(after.sessions['2']).toBe(before.sessions['2']);
    expect(after.sessions['1'].items[0]).toBe(before.sessions['1'].items[0]);
    expect(after.sessions['1'].items).toHaveLength(2);
    // The earlier state is not changed.
    expect(before.sessions['1'].items).toHaveLength(1);
  });

  it('follows a steer through each outcome, and shows a turn made from it on its row', () => {
    const s = script();
    const base = [
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('turn.started', prompt(TURN_1, 'start')),
    ];
    const steered = fold([
      ...base,
      s.ev('turn.steer', {
        steer: STEER_1,
        turn: TURN_1,
        origin: 'owner',
        content_digest: base[0].data.launch_digest,
        content: { text: 'also this' },
      }),
    ]);
    expect(steered.sessions['1'].view.steer_pending).toBe(true);
    expect(wouldSteer(steered.sessions['1'].view)).toBe(false);

    const written = applyEvent(steered, asEvent(s.ev('steer.written', { steer: STEER_1, turn: TURN_1 })));
    expect(written.sessions['1'].view.steer_pending).toBe(true);
    expect(written.sessions['1'].items[1]).toMatchObject({ kind: 'steer', status: 'written' });

    const became = fold(
      [
        s.ev('steer.became_turn', { steer: STEER_1, turn: TURN_1, new_turn: TURN_2 }),
        s.ev('turn.ended', { turn: TURN_1, reason: 'completed' }),
        s.ev('turn.started', { ...prompt(TURN_2, 'also this'), from_steer: STEER_1 }),
      ],
      written,
    );
    const session = became.sessions['1'];
    expect(session.view.steer_pending).toBe(false);
    expect(session.view.turn).toEqual({ turn: TURN_2, state: 'running' });
    // One row for the steer; the turn made from it adds no second bubble.
    expect(session.items.filter((i) => i.kind === 'steer' || i.kind === 'input')).toHaveLength(2);
    expect(session.items[1]).toMatchObject({ status: 'became_turn' });
  });

  it('a discarded steer keeps its cause', () => {
    const s = script();
    const session = fold([
      s.ev('session.opening', opening()),
      s.ev('turn.started', prompt(TURN_1, 'start')),
      s.ev('turn.steer', { steer: STEER_1, turn: TURN_1, origin: 'owner', content_digest: 'x', content: { text: 't' } }),
      s.ev('steer.discarded', { steer: STEER_1, turn: TURN_1, cause: 'stopped' }),
    ]).sessions['1'];
    expect(session.items[1]).toMatchObject({ status: 'discarded', cause: 'stopped' });
    expect(session.view.steer_pending).toBe(false);
  });

  it('a session state change is a line in the transcript and the view', () => {
    const s = script();
    const session = fold([
      s.ev('session.opening', opening()),
      s.ev('session.open', { instance: 1 }),
      s.ev('session.stopping', { cause: 'restart' }),
      s.ev('session.unavailable', { reason: 'not_quiesced', marker_dir: 'm' }),
    ]).sessions['1'];
    expect(session.view.state).toBe('unavailable');
    expect(session.view.unavailable_reason).toBe('not_quiesced');
    expect(session.items).toMatchObject([
      { kind: 'notice', type: 'session.stopping', detail: 'restart' },
      { kind: 'notice', type: 'session.unavailable', detail: 'not_quiesced' },
    ]);
  });

  it('an event of a type this client does not know is kept as unknown, never dropped', () => {
    const s = script();
    const session = fold([s.ev('session.opening', opening()), s.ev('session.from_the_future', {})])
      .sessions['1'];
    expect(session.items).toEqual([
      expect.objectContaining({ kind: 'unknown', type: 'session.from_the_future' }),
    ]);
    // A type that is also an Object prototype member is not mistaken for a known one.
    const odd = fold([s.ev('constructor', {})]).sessions['1'];
    expect(odd.items).toEqual([expect.objectContaining({ kind: 'unknown', type: 'constructor' })]);
  });

  it('a session whose opening was not read (a rotated log) is still shown', () => {
    const s = script();
    const chats = fold([s.ev('turn.started', prompt(TURN_1, 'after rotation'), '9')]);
    expect(chats.sessions['9'].view.state).toBe('open');
    expect(chatName(chats.sessions['9'])).toBe('after rotation');
  });

  it('installation events move the cursor and change no session', () => {
    const s = script();
    const before = fold([s.ev('session.opening', opening())]);
    const after = applyEvent(before, asEvent(s.install('kernel.started', {})));
    expect(after.cursor).toBe('c1.2.0');
    expect(after.sessions).toBe(before.sessions);
  });

  it('names a chat with no input by its number', () => {
    const s = script();
    expect(chatName(fold([s.ev('session.opening', opening())]).sessions['1'])).toBe('Chat 1');
  });

  it('an op naming a tool call in proposed has its arguments only for a content reader', () => {
    const s = script();
    const { content: _c, ...noContent } = proposed('g1.2', TURN_1, 'Read', {});
    const session = fold([
      s.ev('session.opening', opening()),
      s.ev('turn.started', { turn: TURN_1, origin: 'service:timers', input_digest: 'x' }),
      s.ev('op.proposed', noContent),
    ]).sessions['1'];
    expect(session.items[0]).toMatchObject({ kind: 'input', origin: 'service:timers' });
    expect(session.items[0]).not.toHaveProperty('text');
    expect(session.items[1]).not.toHaveProperty('arguments');
  });
});
