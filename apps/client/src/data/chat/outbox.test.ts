// The outbox's pure rules: what a listing, an event and the transcript's
// rows together leave of the owner's messages (docs/app.md section 4.5).

import { describe, expect, it } from 'vitest';
import {
  applyListing,
  messageOfCommand,
  newer,
  sendAgainId,
  sendAgainIds,
  unsentFor,
  type Outbox,
  type OutboxMessage,
} from './outbox';

/** One of the owner's messages, with only the fields a test varies. */
const message = (over: Record<string, unknown>): OutboxMessage =>
  ({
    id: 'm1',
    session: '1',
    text: 'hello',
    seq: 1,
    rev: 1,
    as_turn: false,
    unsettled: false,
    state: 'waiting',
    behind: { reason: 'queued' },
    ...over,
  }) as OutboxMessage;

const outboxOf = (messages: OutboxMessage[]): Outbox => ({
  messages: Object.fromEntries(messages.map((m) => [m.id, m])),
  holds: {},
  pending: {},
});

describe('a listing and the events that arrive while it is out', () => {
  it('a change an event made meanwhile is not undone by the listing, whose copy is older', () => {
    const have = outboxOf([message({ state: 'sending', rev: 3 })]);
    const out = applyListing(
      have,
      { messages: [message({ state: 'waiting', rev: 2 })], holds: [] },
      { messages: new Set(['m1']), holds: new Set() },
    );
    expect(out.messages['m1']).toEqual(message({ state: 'sending', rev: 3 }));
  });

  it('a hold an event lifted meanwhile is not put back by the listing', () => {
    // The event already lifted it, so this device no longer has it.
    const have: Outbox = { messages: {}, holds: {}, pending: {} };
    // The listing was read before the lift, so it still has the hold.
    const out = applyListing(
      have,
      {
        messages: [],
        holds: [{ session: '1', stop: 's1', placedAt: 1, commands: [], recorded: true, unconfirmed: false }],
      },
      { messages: new Set(), holds: new Set(['1']) },
    );
    expect(out.holds['1']).toBeUndefined();
  });

  it('a message the listing no longer has, that no event changed, is dropped as finished', () => {
    const have = outboxOf([message({ state: 'waiting' }), message({ id: 'm2', seq: 2, state: 'sent', outcome: 'turn' })]);
    const out = applyListing(have, { messages: [], holds: [] }, { messages: new Set(), holds: new Set() });
    expect(out.messages['m1']).toBeUndefined();
    // One already finished here stays: it was dropped before, not lost now.
    expect(out.messages['m2']).toMatchObject({ state: 'sent' });
  });

  it('a message the gateway now has is no longer this device’s to post', () => {
    const have: Outbox = {
      messages: {},
      holds: {},
      pending: { m1: { id: 'm1', session: '1', text: 'hello', order: 1, retries: true, maybeStored: true } },
    };
    const out = applyListing(have, { messages: [message({ rev: 1 })], holds: [] }, { messages: new Set(), holds: new Set() });
    expect(out.pending['m1']).toBeUndefined();
    expect(out.messages['m1']).toMatchObject({ state: 'waiting' });
  });

  it('the newer of two copies of a message wins, whatever brought each', () => {
    expect(newer(message({ rev: 2 }), message({ rev: 3 }))).toMatchObject({ rev: 3 });
    expect(newer(message({ rev: 3 }), message({ rev: 2 }))).toMatchObject({ rev: 3 });
    expect(newer(message({ rev: 3 }), message({ rev: 3 }))).toMatchObject({ rev: 3 });
  });
});

describe('which of the owner’s messages the chat shows below the transcript', () => {
  it('one sent, or sending, stays until the transcript has its command’s row, then hides', () => {
    const o = outboxOf([
      message({ state: 'sending', attempt: 'gw.m1.1' }),
      message({ id: 'm2', seq: 2, state: 'sent', outcome: 'turn', attempt: 'gw.m2.1' }),
    ]);
    expect(unsentFor(o, '1')).toHaveLength(2);
    expect(unsentFor(o, '1', { 'gw.m1.1': 4 })).toHaveLength(1);
    expect(unsentFor(o, '1', { 'gw.m1.1': 4, 'gw.m2.1': 5 })).toEqual([]);
  });

  it('one without a command, or with a command the transcript never shows, stays', () => {
    expect(unsentFor(outboxOf([message({ state: 'sent', outcome: 'turn' })]), '1')).toHaveLength(1);
    expect(
      unsentFor(outboxOf([message({ state: 'sent', outcome: 'turn', attempt: 'gw.m1.1' })]), '1', {
        'other': 4,
      }),
    ).toHaveLength(1);
  });

  it('one waiting, kept or refused shows; one taken back does not', () => {
    const o = outboxOf([
      message({ state: 'waiting' }),
      message({ id: 'm2', seq: 2, state: 'kept' }),
      message({ id: 'm3', seq: 3, state: 'refused', code: 'budget' }),
      message({ id: 'm4', seq: 4, state: 'taken_back' }),
    ]);
    expect(unsentFor(o, '1').map((e) => (e.kind === 'message' ? e.message.id : e.pending.id))).toEqual([
      'm1',
      'm2',
      'm3',
    ]);
    expect(unsentFor(o, '2')).toEqual([]);
  });

  it('this device’s pending messages show after the gateway’s, in the order written', () => {
    const o: Outbox = {
      messages: { m1: message({ seq: 1 }) },
      holds: {},
      pending: {
        p2: { id: 'p2', session: '1', text: 'b', order: 2, retries: true, maybeStored: false },
        p1: { id: 'p1', session: '1', text: 'a', order: 1, retries: true, maybeStored: false },
      },
    };
    expect(unsentFor(o, '1').map((e) => (e.kind === 'message' ? e.message.id : e.pending.id))).toEqual([
      'm1',
      'p1',
      'p2',
    ]);
  });
});

describe('the IDs a steer is sent again under', () => {
  it('the first is the same for every tap and device; the rest add a count', () => {
    // The first few: a consumer stops at the first unused one, so these
    // are all it ever asks for.
    const ids: string[] = [];
    for (const id of sendAgainIds('1', 'a'.repeat(32))) {
      ids.push(id);
      if (ids.length === 3) break;
    }
    expect(ids[0]).toBe(sendAgainId('1', 'a'.repeat(32)));
    expect(ids[1]).toBe(`${ids[0]}.2`);
    expect(ids[2]).toBe(`${ids[0]}.3`);
    // Only IDs the gateway takes: none longer than its limit.
    for (const id of ids) expect(id.length).toBeLessThanOrEqual(100);
  });

  it('a steer too long for a plain ID is named by hashes, and those go again too', () => {
    const base = sendAgainId('1', 'x'.repeat(128));
    expect(base).toMatch(/^again\.1\.[0-9a-f]{8}\.[0-9a-f]{8}$/);
    const ids: string[] = [];
    for (const id of sendAgainIds('1', 'x'.repeat(128))) {
      ids.push(id);
      if (ids.length === 2) break;
    }
    expect(ids).toEqual([base, `${base}.2`]);
  });

  it('a command the gateway made names the message it was made for', () => {
    expect(messageOfCommand('gw.m1.2')).toBe('m1');
    expect(messageOfCommand('gw.again.1.x.2')).toBe('again.1.x');
    expect(messageOfCommand('x1')).toBeUndefined();
    expect(messageOfCommand('gw.m1')).toBeUndefined();
    expect(messageOfCommand(undefined)).toBeUndefined();
  });
});
