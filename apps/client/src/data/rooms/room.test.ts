// The room's log: every entry read, and everything the room shows computed
// from the entries alone.

import { afterEach, beforeEach, describe, expect, it, vi, type MockInstance } from 'vitest';
import { parseEntry } from './entries';
import {
  currentPins,
  deliveryKey,
  isApproved,
  isStale,
  presentMembers,
  stageOf,
  tapsFor,
  waitingDeliveries,
  type Room,
} from './room';
import { cycle, fold, recorder, SHA_1, SHA_2 } from './test-fixtures';

let warn: MockInstance;
beforeEach(() => {
  warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
});
afterEach(() => warn.mockRestore());

const pin = (r: Room, seq: number) => {
  const p = r.pins.get(seq);
  if (!p) throw new Error(`no pin ${seq}`);
  return p;
};

describe('reading entries', () => {
  it('reads every entry of a recorded cycle', () => {
    const room = fold(cycle().entries);
    expect(room.entries.filter((e) => e.kind === 'unknown')).toEqual([]);
    expect(warn).not.toHaveBeenCalled();
  });

  it.each([
    ['a kind from a newer service', { kind: 'poll', author: 'owner', seq: 9, at: 5 }, 'poll'],
    ['a status from a newer service', { kind: 'status', event: 'paused', author: 'room', seq: 9, at: 5 }, 'status paused'],
    ['an event named like a built-in', { kind: 'status', event: 'constructor', author: 'room', seq: 9, at: 5 }, 'status constructor'],
    ['a message without its text', { kind: 'message', mentions: [], author: 'owner', seq: 9, at: 5 }, 'message (unreadable)'],
    ['an entry without its number', { kind: 'message', mentions: [], text: 'x', author: 'owner', at: 5 }, 'message (unreadable)'],
  ])('%s keeps its place and is named', (_name, wire, what) => {
    const e = parseEntry('9', JSON.stringify(wire));
    expect(e).toMatchObject({ kind: 'unknown', what, seq: 9, cursor: '9', at: 5 });
    expect(warn).toHaveBeenCalledTimes(1);
  });

  it('an entry that is not JSON keeps its place', () => {
    expect(parseEntry('9', '{')).toMatchObject({ kind: 'unknown', cursor: '9', author: 'room' });
  });
});

describe('the room is its log', () => {
  it('is the same however its entries arrive', () => {
    const { entries } = cycle();
    const whole = fold(entries);
    for (let cut = 1; cut < entries.length; cut += 1) {
      expect(fold(entries.slice(cut), fold(entries.slice(0, cut)))).toEqual(whole);
    }
  });

  it('has its name, members and settings', () => {
    const c = cycle();
    c.status('budget', { budget: 20 }, 'owner');
    c.status('member_removed', { handle: 'planner' }, 'owner');
    const room = fold(c.entries);
    expect(room.name).toBe('Kernel network design');
    expect(room.budget).toBe(20);
    expect(presentMembers(room).map((m) => m.handle)).toEqual(['reviewer', 'builder', 'codereview']);
    // The removed member's own colour does not pass to another.
    expect(room.members.get('codereview')?.order).toBe(3);
  });

  it('an entry that names nothing in the log is reported, and the room still draws', () => {
    const c = cycle('stop');
    c.add('reviewer', 'verdict', { pin: 999, verdict: 'approve', independent: { answer: 'unknown' } });
    c.status('member_started', { handle: 'nobody', started: true });
    const room = fold(c.entries);
    expect(room.hold?.reason).toBe('start_implementing');
    expect(warn).toHaveBeenCalledTimes(2);
  });
});

describe('the turn budget (section 4.1)', () => {
  it('is the one the log gives, and 12 until it gives one', () => {
    const r = recorder();
    expect(fold(r.entries).budget).toBe(12);
    r.status('opened', { name: 'Room', budget: 5 }, 'owner');
    expect(fold(r.entries).budget).toBe(5);
    r.status('budget', { budget: 30 }, 'owner');
    expect(fold(r.entries).budget).toBe(30);
  });

  function room() {
    const r = recorder();
    r.status('opened', { name: 'Room', budget: 4 }, 'owner');
    r.member('a', '1');
    r.member('b', '2');
    return r;
  }

  it('counts agents’ dispatches, not posts, and not the owner’s mentions', () => {
    const r = room();
    const m = r.say('owner', 'Go', 'a');
    r.delivery(m, 'a', 'outcome', { reason: 'turn' });
    r.delivery(r.say('a', 'Hi', 'b'), 'b', 'waiting', { reason: 'recipient_busy' });
    expect(fold(r.entries).used).toBe(0);
    r.delivered(r.say('a', 'Hi', 'b'), 'b');
    expect(fold(r.entries).used).toBe(1);
  });

  it('an attempt with no answer keeps its slot, also when its delivery is dropped', () => {
    const r = room();
    const m = r.say('a', 'Hi', 'b');
    r.delivery(m, 'b', 'dispatched');
    r.delivery(m, 'b', 'unknown');
    r.delivery(m, 'b', 'dropped', { reason: 'stopped' });
    expect(fold(r.entries).used).toBe(1);
  });

  it.each(['refused', 'withdrawn'])('a %s attempt gives its slot back once, and the next takes one', (state) => {
    const r = room();
    const m = r.say('a', 'Hi', 'b');
    r.delivery(m, 'b', 'dispatched');
    r.delivery(m, 'b', state);
    r.delivery(m, 'b', state);
    expect(fold(r.entries).used).toBe(0);
    r.delivery(m, 'b', 'dispatched');
    expect(fold(r.entries).used).toBe(1);
  });

  it('a release that arrives after the owner has acted changes nothing in the new window', () => {
    const r = room();
    const late = r.say('a', 'Hi', 'b');
    r.delivery(late, 'b', 'dispatched');
    r.say('owner', 'Carry on', 'a');
    r.delivered(r.say('b', 'Done', 'a'), 'a');
    r.delivery(late, 'b', 'refused', { code: 'busy' });
    expect(fold(r.entries).used).toBe(1);
  });

  it.each([
    ['a post that mentions someone', (r: ReturnType<typeof recorder>) => r.say('owner', 'x', 'a'), 0],
    ['Continue', (r: ReturnType<typeof recorder>) => r.status('hold_ended', { tap: 'continue' }, 'owner'), 0],
    ['Go', (r: ReturnType<typeof recorder>) => r.status('hold_ended', { tap: 'go' }, 'owner'), 0],
    ['Not yet', (r: ReturnType<typeof recorder>) => r.status('hold_ended', { tap: 'not_yet' }, 'owner'), 1],
    ['Drop', (r: ReturnType<typeof recorder>) => r.status('hold_ended', { tap: 'drop' }, 'owner'), 1],
    ['a post that mentions no one', (r: ReturnType<typeof recorder>) => r.say('owner', 'x'), 1],
  ])('after %s the count is right', (_name, act, used) => {
    const r = room();
    r.delivered(r.say('a', 'Hi', 'b'), 'b');
    act(r);
    expect(fold(r.entries).used).toBe(used);
  });
});

describe('holds and stops (section 4.5)', () => {
  it('Go and Not yet are for a stop alone, Continue for every other hold, Drop for all', () => {
    const at = (reason: string) => {
      const r = recorder();
      r.status('hold', { reason });
      return tapsFor(fold(r.entries).hold!);
    };
    expect(at('start_implementing')).toEqual(['go', 'not_yet', 'drop']);
    for (const reason of ['turn_budget', 'no_progress', 'interrupted', 'stopped', 'kernel_refused']) {
      expect(at(reason)).toEqual(['continue', 'drop']);
    }
  });

  it('the owner’s mention starts the implementer and leaves the stop open (decision 13)', () => {
    const c = cycle('stop');
    c.say('owner', 'Start with the tests.', 'builder');
    c.status('member_started', { handle: 'builder', started: true });
    const room = fold(c.entries);
    expect(room.members.get('builder')?.started).toBe(true);
    expect(room.openStop?.seq).toBe(c.at.stop);
    expect(room.hold?.reason).toBe('start_implementing');
    expect(waitingDeliveries(room)).toHaveLength(1);
  });

  it('an answer closes the stop and stays with it', () => {
    const c = cycle('go');
    const room = fold(c.entries);
    expect(room.hold).toBeUndefined();
    expect(room.openStop).toBeUndefined();
    expect(room.answers.get(c.at.stop)).toBe('go');
    expect(room.deliveries.get(deliveryKey(c.at.start, 'builder'))?.state).toBe('delivered');
    expect(room.used).toBe(1);
  });
});

describe('objects and verdicts (section 3.5)', () => {
  it('a superseded pin is stale, and its line shows the latest', () => {
    const c = cycle('stop');
    const room = fold(c.entries);
    expect(isStale(room, pin(room, c.at.plan1))).toBe(true);
    expect(currentPins(room).map((p) => [p.entry.seq, p.line])).toEqual([[c.at.plan2, c.at.plan1]]);
    expect(stageOf(room, pin(room, c.at.plan2))).toBe('approved');
  });

  it('a reviewer’s latest verdict counts, and any reviewer can hold the approval back', () => {
    const c = cycle('stop');
    const say = (who: string, verdict: string) => {
      c.add(who, 'verdict', { pin: c.at.plan2, verdict, independent: { answer: 'unknown' } });
      const room = fold(c.entries);
      return [isApproved(pin(room, c.at.plan2)), stageOf(room, pin(room, c.at.plan2))];
    };
    expect(say('builder', 'changes')).toEqual([false, 'changes requested']);
    expect(say('builder', 'incomplete')).toEqual([false, 'in review']);
    expect(say('builder', 'approve')).toEqual([true, 'approved']);
  });

  it('a pin is a draft until someone is asked about it', () => {
    const r = recorder();
    const object = { type: 'artifact', id: 'p', revision: '1', sha256: 'a' };
    const p = r.add('a', 'pin', { object, title: 'Plan', publishers: [] });
    let room = fold(r.entries);
    expect(stageOf(room, pin(room, p))).toBe('draft');
    r.say('a', 'Please review', 'b', { cites: p });
    room = fold(r.entries);
    expect(stageOf(room, pin(room, p))).toBe('in review');
  });

  it('a pull request’s verdicts go stale when its recorded head moves, and it shows merged', () => {
    const c = cycle();
    const pr = c.entries.find((e) => e.kind === 'pin' && (e.object as { type: string }).type === 'pr')!.seq;
    let room = fold(c.entries);
    expect(isStale(room, pin(room, pr))).toBe(false);
    expect(stageOf(room, pin(room, pr))).toBe('PR open');
    const at = { repository: 'example/app', number: 31 };
    c.status('pull_request', { ...at, head: SHA_2, state: 'open' });
    room = fold(c.entries);
    expect(isStale(room, pin(room, pr))).toBe(true);
    c.status('pull_request', { ...at, head: SHA_2, state: 'merged' });
    room = fold(c.entries);
    expect(stageOf(room, pin(room, pr))).toBe('merged');
  });

  it('a publisher recorded later joins every pin of that object, and no other', () => {
    const c = cycle();
    const object = { type: 'commit', repository: 'example/app', sha: SHA_1 };
    c.status('publisher_added', { object, who: 'owner' });
    const room = fold(c.entries);
    const commit = [...room.pins.values()].find((p) => p.entry.object.type === 'commit');
    expect(commit?.publishers.map((p) => p.who)).toEqual(['builder', 'owner']);
    expect(pin(room, c.at.plan2).publishers.map((p) => p.who)).toEqual(['planner']);
  });
});
