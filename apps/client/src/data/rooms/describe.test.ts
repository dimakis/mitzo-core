// The words for a room, and what a member shows from the kernel's state.

import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { applyEvents, EMPTY_CHATS, type ChatSession } from '../chat/model';
import { parseHold, type Hold } from '../chat/outbox';
import { asEvent, opening, prompt, script, stopAdmitted, TURN_1, waitingSession, type Wire } from '../chat/test-fixtures';
import type { NeedsYouItem } from '../gateway';
import {
  budgetLine,
  deliveryText,
  DROP_REASONS,
  dropText,
  HOLD_REASONS,
  holdText,
  independenceText,
  memberStatus,
  pinLabel,
  publishersText,
  receiptText,
  statusText,
  WAIT_REASONS,
} from './describe';
import type { EntryOf } from './entries';
import type { Member } from './room';
import { asEntry, cycle, fold, recorder } from './test-fixtures';

beforeEach(() => void vi.spyOn(console, 'warn').mockImplementation(() => {}));
afterEach(() => vi.restoreAllMocks());

const doc = readFileSync(resolve(process.cwd(), '../../docs/rooms.md'), 'utf8');

describe('the closed lists', () => {
  /** The codes a row of section 5.6's table of reasons names. */
  const listed = (row: string) => {
    const line = doc.split('\n').find((l) => l.startsWith(`| ${row} |`));
    return [...(line ?? '').matchAll(/`([a-z_]+)`/g)].map((m) => m[1]).sort();
  };
  it.each([
    ['Held', HOLD_REASONS],
    ['Waiting', WAIT_REASONS],
    ['Dropped', DROP_REASONS],
  ])('every %s reason in docs/rooms.md has words, and no other', (row, table) => {
    expect(listed(row).length).toBeGreaterThan(0);
    expect(Object.keys(table).sort()).toEqual(listed(row));
  });

  it('a reason this client does not know is named', () => {
    const r = recorder();
    r.status('hold', { reason: 'full_moon' });
    const room = fold(r.entries);
    expect(holdText(room, room.hold!)).toContain('full_moon');
  });
});

describe('what a member shows', () => {
  const chat = (events: Wire[]): ChatSession => applyEvents(EMPTY_CHATS, events.map(asEvent)).sessions['1'];
  const member = (over: Partial<Member> = {}): Member => ({
    ...([...fold(cycle('stop').entries).members.values()][0] as Member),
    session: '1',
    started: true,
    ...over,
  });
  const open = (s = script(), mode = 'agent') => [
    s.ev('session.opening', opening(mode)),
    s.ev('session.open', { instance: 1 }),
  ];
  const working = (s = script()) => [...open(s), s.ev('turn.started', prompt(TURN_1, 'x'))];
  const need = (kind: string, reason = 'x', detail = {}): NeedsYouItem => ({
    id: kind,
    kind,
    group: 'blocking',
    reason,
    since: 1,
    cursor: 'c1.1.0',
    session: '1',
    detail,
    resolve: [],
  });
  const stop = (answer: Record<string, unknown> = stopAdmitted(), over = {}): Hold =>
    parseHold({
      session: '1',
      stop: 's',
      placed_at_ms: 1,
      recorded: true,
      commands: [
        { params: { id: 'c', owner: 'o', generation: 1, command: { method: 'session.restart', session: '1', instance: 1 } }, ...answer },
      ],
      ...over,
    })!;
  const state = (c: ChatSession | undefined, m = member(), h?: Hold, n: NeedsYouItem[] = []) =>
    memberStatus(m, c, h, n);

  it('working, idle, and an implementer not started', () => {
    expect(state(chat(working())).state).toBe('working');
    expect(state(chat(open())).state).toBe('idle');
    expect(state(chat(open()), member({ started: false })).state).toBe('not_started');
    // A member in Ask is no implementer: there is nothing to start.
    expect(state(chat(open(script(), 'ask')), member({ started: false })).state).toBe('idle');
    expect(state(undefined).state).toBe('unread');
  });

  it('needs you, with what for', () => {
    const s = state(chat(waitingSession()), member(), undefined, [need('approval_waiting', 'x', { tool: 'Bash' })]);
    expect(s).toEqual({ state: 'needs_you', label: 'Needs you', detail: 'Bash is waiting for your approval.' });
  });

  it('a recovery hold, which does not hide that it works', () => {
    const hold = [need('recovery_hold')];
    expect(state(chat(open()), member(), undefined, hold).state).toBe('recovery_hold');
    const busy = state(chat(working()), member(), undefined, hold);
    expect(busy.state).toBe('working');
    expect(busy.detail).toContain('half done');
  });

  it('blocked, with its reason', () => {
    const s = state(chat(open()), member(), undefined, [need('model_access', 'session_budget')]);
    expect(s).toMatchObject({ state: 'blocked', detail: 'This chat has spent its budget.' });
    const held = state(chat(open()), member(), stop(undefined, { commands: [] }));
    expect(held.state).toBe('blocked');
    expect(held.detail).toContain('in its own chat');
  });

  it('unavailable, whatever the stop says', () => {
    const s = script();
    const c = chat([...open(s), s.ev('session.unavailable', { instance: 1, reason: 'not_quiesced' })]);
    expect(state(c, member(), stop())).toMatchObject({ state: 'unavailable' });
  });

  describe('after a stop (section 4.6)', () => {
    const quiesced = () => {
      const s = script();
      return chat([...open(s), s.ev('session.quiesced', { instance: 1 })]);
    };
    it('is stopping until the kernel shows it stopped', () => {
      expect(state(chat(working()), member(), stop()).state).toBe('stopping');
      expect(state(quiesced(), member(), stop()).state).toBe('stopped');
      const noEffect = { answer: 'result', result: { answer: 'no_effect' } };
      expect(state(quiesced(), member(), stop(noEffect)).state).toBe('stopped');
    });
    it('is not called stopped while a message has no answer', () => {
      expect(state(quiesced(), member({ unconfirmed: true }), stop()).state).toBe('stop_unconfirmed');
    });
    it.each([
      ['no answer', { answer: 'none' }],
      ['a refusal', { answer: 'refused', refused: { code: 'stale' } }],
      ['a gateway failure', { answer: 'gateway', code: 'kernel_unreachable' }],
    ])('is incomplete with %s to the restart', (_name, answer) => {
      const s = state(chat(working()), member(), stop(answer));
      expect(s.state).toBe('stop_incomplete');
      expect(s.detail).toContain('Stop incomplete');
    });
    it('is incomplete while the stop is not on record', () => {
      expect(state(quiesced(), member(), stop(undefined, { recorded: false })).state).toBe('stop_incomplete');
    });
    it('is incomplete while services have not confirmed the hold, also once quiesced', () => {
      for (const c of [chat(working()), quiesced()]) {
        expect(state(c, member(), stop(undefined, { unconfirmed: true }))).toMatchObject({
          state: 'stop_incomplete',
          detail: 'Services have not confirmed the hold yet.',
        });
      }
    });
    it('is incomplete when it started again', () => {
      const s = script();
      const c = chat([
        ...open(s),
        s.ev('session.quiesced', { instance: 1 }),
        s.ev('session.opening', { ...opening(), instance: 2 }),
        s.ev('session.open', { instance: 2 }),
      ]);
      expect(state(c, member(), stop()).detail).toBe('It started again after the stop.');
    });
  });
});

describe('what became of a message', () => {
  it('an agent’s mention: held, waiting, and dropped, each with why', () => {
    const c = cycle('stop');
    const at = (room = fold(c.entries)) => deliveryText(room, [...room.deliveries.values()].at(-1)!);
    expect(at()).toBe('Held');
    c.status('hold_ended', { tap: 'continue' });
    c.delivery(c.at.start, 'builder', 'waiting', { reason: 'recipient_busy' });
    expect(at()).toBe('Waiting: they are working');
    c.delivery(c.at.start, 'builder', 'unknown');
    expect(at()).toContain('Not confirmed');
    c.delivery(c.at.start, 'builder', 'dropped', { reason: 'cite_required' });
    expect(at()).toBe('Not delivered: it did not name what to work on');
    c.delivery(c.at.start, 'builder', 'dropped', { code: 'budget' });
    expect(at()).toContain('The budget does not allow this.');
  });

  it('the owner’s: the gateway’s record, then the outcome the log keeps', () => {
    const waiting = { state: 'waiting', behind: { reason: 'pending_steer' } } as const;
    const sent = { ...waiting, id: 'p.a', session: '1', text: 'x', seq: 1, rev: 1, as_turn: false, unsettled: false };
    expect(receiptText(undefined, sent)).toContain('one steer at a time');
    const outcome = { message: 1, to: 'a', state: 'outcome' } as const;
    expect(receiptText({ ...outcome, reason: 'taken' }, sent)).toBe('Read during this turn');
    expect(receiptText({ ...outcome, code: 'closed' }, undefined)).toBe('Not sent: The session is closed.');
    expect(receiptText(undefined, undefined)).toContain('not known yet');
  });
});

describe('other words', () => {
  it('a hold, its count, and what Drop discards', () => {
    const c = cycle('stop');
    c.status('hold', { reason: 'turn_budget' });
    let room = fold(c.entries);
    expect(holdText(room, room.hold!)).toBe('Turn budget used · 2 of 8');
    expect(budgetLine(room)).toBe('2 of 8 agent turns');
    expect(dropText(room)).toBe('Drop the 1 waiting message?');
    c.status('hold', { reason: 'kernel_refused', code: 'capacity' });
    room = fold(c.entries);
    expect(holdText(room, room.hold!)).toContain('The kernel is at capacity.');
  });

  it('an object, who published it, and what is not known of a review', () => {
    const c = cycle();
    const room = fold(c.entries);
    const pins = [...room.pins.values()];
    expect(pins.map((p) => pinLabel(p.entry))).toEqual(['Plan r1', 'Plan r2', 'Retry rule · 1a2b3c4', 'PR 31']);
    expect(publishersText(pins[1])).toBe('Published by @planner (claude)');
    const verdict = room.entries.find((e) => e.kind === 'verdict') as EntryOf<'verdict'>;
    expect(independenceText(verdict)).toBe('Independent: not known');
    const same = { ...verdict, independent: { answer: 'no', reason: 'same_family' } as const };
    expect(independenceText(same)).toContain('same model family');
  });

  it('every status entry has a line, or a place of its own', () => {
    const r = recorder();
    r.member('a', '1', { sees: 'everything' });
    r.status('turn_ended', { handle: 'a', turn: 't', how: 'no_post' });
    r.status('turn_ended', { handle: 'a', turn: 't', how: 'limit' });
    r.status('pull_request', { repository: 'e/a', number: 3, head: 'x', state: 'merged' });
    r.status('member_stop', { handle: 'a', state: 'unconfirmed' });
    expect(r.entries.map((e) => statusText(asEntry(e) as EntryOf<'status'>))).toEqual([
      '@a joined and can read the conversation so far',
      '@a finished without posting',
      '@a: The turn reached a limit',
      'PR 3 · merged',
      null,
    ]);
  });
});
