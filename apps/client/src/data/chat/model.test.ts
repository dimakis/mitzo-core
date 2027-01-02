import { describe, expect, it } from 'vitest';
import {
  applyEvent,
  applyEvents,
  applyRead,
  chatsFromList,
  parseSessionRead,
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
  proposedPush,
  script,
  STEER_1,
  TURN_1,
  TURN_2,
  waitingSession,
  wireView,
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

  it('a write to GitHub waits for its answer with no turn, and is kept whole or not at all', () => {
    const s = script();
    const push = proposedPush('g1.3');
    const { write, arguments: text } = push.content;
    const waiting = (content: unknown) =>
      pendingApprovals(
        fold([
          s.ev('session.opening', opening()),
          s.ev('op.proposed', { ...push, content }),
          s.ev('op.awaiting_approval', { op: 'g1.3', approval: '4', expires_at: 1, shown: {} }),
        ]).sessions['1'],
      )[0];
    expect(waiting(push.content)).toMatchObject({
      tool: 'R-push',
      write: true,
      native: false,
      arguments: { ...write, text },
    });
    expect(waiting(push.content)).not.toHaveProperty('turn');
    for (const part of [undefined, { arguments: text }, { write }]) {
      expect(waiting(part)).toMatchObject({ write: true });
      expect(waiting(part)).not.toHaveProperty('arguments');
    }
  });
});

describe('sessions read from the gateway', () => {
  it("reads a session_view with the gateway's name, and refuses anything else", () => {
    expect(
      parseSessionRead(
        wireView('7', {
          turn: { turn: TURN_1, state: 'running' },
          name: 'Deploy',
          name_source: 'first_input',
          last_input_at: 42,
        }),
      ),
    ).toEqual({
      view: {
        session: '7',
        state: 'open',
        session_revision: 5,
        instance: 1,
        turn: { turn: TURN_1, state: 'running' },
        steer_pending: false,
        mode: 'agent',
        policy_revision: 1,
        awaiting_approval: false,
        outcome_unknown: false,
        budget: 100,
        spent: 3,
      },
      name: 'Deploy',
      nameSource: 'first_input',
      lastInputAt: 42,
    });
    for (const bad of [
      null,
      'x',
      { session: '7' },
      wireView('7', { state: 'sleeping' }),
      wireView('7', { name: '' }),
      wireView('7', { turn: { turn: TURN_1, state: 'odd' } }),
      wireView('7', { awaiting_approval: 'yes' }),
    ]) {
      expect(parseSessionRead(bad)).toBeNull();
    }
  });

  it('reads a run, and any input of the owner’s makes it a chat', () => {
    const read = parseSessionRead(
      wireView('7', { run: { service: 'maintenance' }, last_activity_at: 42 }),
    )!;
    expect(read).toMatchObject({ run: { service: 'maintenance' }, lastActivityAt: 42 });
    const listed = chatsFromList([read], 'c1.40.0');
    expect(listed.sessions['7'].run).toEqual({ service: 'maintenance' });
    const s = script('7', 40, 5);
    const service = applyEvent(
      listed,
      asEvent(s.ev('turn.started', prompt(TURN_1, 'Next', 'service:maintenance'))),
    );
    expect(service.sessions['7'].run).toEqual({ service: 'maintenance' });
    expect(service.sessions['7'].lastActivityAt).toBeGreaterThan(42);
    const steer = { steer: STEER_1, turn: TURN_1, origin: 'owner', content_digest: 'x' };
    const owner = applyEvent(service, asEvent(s.ev('turn.steer', steer)));
    expect(owner.sessions['7'].run).toBeUndefined();
    // Only what names a service is a run: anything else is a chat.
    for (const odd of [null, 'maintenance', {}, { service: 3 }]) {
      expect(parseSessionRead(wireView('7', { run: odd }))?.run).toBeUndefined();
    }
  });

  it('asks once whether a session a service writes in is a run', () => {
    // Named already, so its name gives no reason to read it again.
    const read = parseSessionRead(wireView('7', { name: 'Nightly', name_source: 'title' }))!;
    let chats = chatsFromList([read], 'c1.40.0');
    const s = script('7', 40, 5);
    const asked = (origin: string, turn: string) => {
      const reads = new Set<string>();
      chats = applyEvents(chats, [asEvent(s.ev('turn.started', prompt(turn, '', origin)))], reads);
      return reads.has('7');
    };
    expect(asked('service:maintenance', TURN_1)).toBe(true);
    expect(asked('service:maintenance', TURN_2)).toBe(false);
    // The owner's chat is one already: a service's later input asks nothing.
    chats = chatsFromList([read], 'c1.40.0');
    expect(asked('owner', TURN_1)).toBe(false);
    expect(asked('service:maintenance', TURN_2)).toBe(false);
    // So is one the gateway says he has written in.
    const written = parseSessionRead(wireView('7', { name: 'Mine', name_source: 'title', last_input_at: 4 }))!;
    chats = chatsFromList([written], 'c1.40.0');
    expect(asked('service:maintenance', TURN_1)).toBe(false);
  });

  it('asks of a session first seen as it opens, though its first input is empty', () => {
    // An empty input names nothing, so its name gives no reason to read it.
    const s = script('7');
    const reads = new Set<string>();
    applyEvents(
      EMPTY_CHATS,
      [
        asEvent(s.ev('session.opening', opening())),
        asEvent(s.ev('session.open', { instance: 1 })),
        asEvent(s.ev('turn.started', prompt(TURN_1, '', 'service:maintenance'))),
      ],
      reads,
    );
    expect([...reads]).toEqual(['7']);
  });

  it('a read older than an event already folded is stale and changes nothing', () => {
    const s = script('7', 40, 5);
    const listed = chatsFromList([parseSessionRead(wireView('7'))!], 'c1.40.0');
    const after = applyEvent(listed, asEvent(s.ev('session.mode_changed', { mode: 'auto', policy_revision: 2 })));
    const older = applyRead(after, parseSessionRead(wireView('7', { mode: 'ask' }))!, 'c1.40.0');
    expect(older.stale).toBe(true);
    expect(older.chats).toBe(after);
    const newer = applyRead(after, parseSessionRead(wireView('7', { mode: 'auto' }))!, 'c1.41.0');
    expect(newer.stale).toBe(false);
    // The newer read keeps the rows and moves the last input time forward only.
    expect(newer.chats.sessions['7'].items).toBe(after.sessions['7'].items);
  });

  it('a session read with an approval waiting keeps it until a read says otherwise', () => {
    const s = script('7', 40, 5);
    const listed = chatsFromList(
      [parseSessionRead(wireView('7', { awaiting_approval: true }))!],
      'c1.40.0',
    );
    const reads = new Set<string>();
    // A newer operation is proposed, waits, and is answered: the earlier one may still wait.
    const after = applyEvents(
      listed,
      [
        s.ev('op.proposed', proposed('g1.20', TURN_1, 'Read', {})),
        s.ev('op.awaiting_approval', { op: 'g1.20', approval: '4', expires_at: 1, shown: [] }),
        s.ev('op.dispatching', { op: 'g1.20', policy_revision: 1, target: { instance: 1 } }),
      ].map(asEvent),
      reads,
    );
    expect(after.sessions['7'].view.awaiting_approval).toBe(true);
    expect(reads).toEqual(new Set(['7']));
  });

  it('a session first seen after its opening takes its flags from reads, as a listed one does', () => {
    const s = script('9', 40, 5);
    const reads = new Set<string>();
    const seen = applyEvents(
      EMPTY_CHATS,
      [asEvent(s.ev('op.awaiting_approval', { op: 'g1.3', approval: '1', expires_at: 1, shown: [] }))],
      reads,
    );
    expect(seen.sessions['9'].fromRead).toBe(true);
    expect(reads).toEqual(new Set(['9']));
    const read = applyRead(
      seen,
      parseSessionRead(wireView('9', { awaiting_approval: true, session_revision: 6 }))!,
      'c1.41.0',
    ).chats;
    // A later operation's answer does not clear the flag the read set.
    const after = applyEvents(
      read,
      [
        s.ev('op.proposed', proposed('g1.30', TURN_1, 'Read', {})),
        s.ev('op.awaiting_approval', { op: 'g1.30', approval: '2', expires_at: 1, shown: [] }),
        s.ev('op.dispatching', { op: 'g1.30', policy_revision: 1, target: { instance: 1 } }),
      ].map(asEvent),
    );
    expect(after.sessions['9'].view.awaiting_approval).toBe(true);
  });

  it('a session folded from its opening needs no read for its flags', () => {
    const reads = new Set<string>();
    const s = script();
    applyEvents(
      EMPTY_CHATS,
      [
        ...waitingSession(s),
        s.ev('op.dispatching', { op: 'g1.1', policy_revision: 1, target: { instance: 1 } }),
      ].map(asEvent),
      reads,
    );
    // Only the name is asked for, once, at the first input.
    expect(reads).toEqual(new Set(['1']));
    const again = new Set<string>();
    const chats = fold(waitingSession(script()));
    applyEvents(chats, [asEvent(script('1', 6, 6).ev('turn.started', prompt(TURN_2, 'x')))], again);
    expect(again).toEqual(new Set());
  });
});
