// Recorded room entries in the wire's shape (docs/rooms.md section 5.6), for
// tests. Everything here is made up: no real log, name or reference.

import { parseEntry, type Entry } from './entries';
import { applyEntries, EMPTY_ROOM, type Room } from './room';

export type WireEntry = Record<string, unknown> & { seq: number; kind: string; author: string };

const T0 = 1_796_950_000_000;

/** Makes entries with increasing numbers. */
export function recorder(from = 0) {
  let seq = from;
  const entries: WireEntry[] = [];
  /** Adds an entry and returns its number. */
  const add = (author: string, kind: string, fields: Record<string, unknown> = {}): number => {
    seq += 1;
    entries.push({ seq, at: T0 + seq * 60_000, author, kind, ...fields });
    return seq;
  };
  const status = (event: string, fields: Record<string, unknown> = {}, author = 'room') =>
    add(author, 'status', { event, ...fields });
  return {
    entries,
    add,
    status,
    member: (handle: string, session: string, fields: Record<string, unknown> = {}) =>
      status(
        'member_added',
        { handle, session, engine: 'claude', model: 'claude-model', family: 'claude', sees: 'from_joining', ...fields },
        'owner',
      ),
    /** A message, and for an agent's mention its first delivery entry. */
    say(author: string, text: string, to?: string | string[], fields: Record<string, unknown> = {}): number {
      const mentions = to === undefined ? [] : [to].flat();
      return add(author, 'message', { text, mentions, ...fields });
    },
    delivery: (message: number, to: string, state: string, fields: Record<string, unknown> = {}) =>
      add('room', 'delivery', { message, to, state, cause: message, ...fields }),
    /** A delivery that went all the way. */
    delivered(message: number, to: string) {
      add('room', 'delivery', { message, to, state: 'dispatched', cause: message });
      return add('room', 'delivery', { message, to, state: 'delivered', turn: 't'.repeat(32), cause: message });
    },
  };
}

export const asEntry = (w: WireEntry): Entry => parseEntry(String(w.seq), JSON.stringify(w));
export const fold = (entries: readonly WireEntry[], from: Room = EMPTY_ROOM): Room =>
  applyEntries(from, entries.map(asEntry));

export const SHA_1 = '1a2b3c4d'.repeat(5);
export const SHA_2 = '9f8e7d6c'.repeat(5);
const plan = (revision: string) => ({ type: 'artifact', id: 'plan', revision, sha256: revision.repeat(64) });

/** The sessions of the recorded cycle's members. */
export const SESSIONS = { planner: '11', reviewer: '12', builder: '13', codereview: '14' };

/**
 * The owner's cycle of docs/rooms.md section 3.6: plan, review, revision,
 * approval, the stop before the builder, the build, its review, and the pull
 * request. `until` stops the recording there.
 */
export function cycle(until: 'stop' | 'go' | 'pull_request' = 'pull_request') {
  const r = recorder();
  const gpt = { engine: 'codex', model: 'gpt-model', family: 'gpt' };
  r.status('opened', { name: 'Kernel network design', budget: 12 }, 'owner');
  r.member('planner', SESSIONS.planner);
  const idea = r.say('owner', 'Plan the network slice.', 'planner', { post: 'post-1' });
  r.delivery(idea, 'planner', 'outcome', { reason: 'turn' });
  const claude = (who: string) => ({ who, family: 'claude' });
  const plan1 = r.add('planner', 'pin', { object: plan('1'), title: 'Plan', publishers: [claude('planner')] });
  r.member('reviewer', SESSIONS.reviewer, gpt);
  r.member('builder', SESSIONS.builder);
  const ask = r.say('owner', 'Review the plan.', 'reviewer', { post: 'post-2', cites: plan1 });
  r.delivery(ask, 'reviewer', 'outcome', { reason: 'turn' });
  const independent = { answer: 'unknown' };
  r.add('reviewer', 'verdict', { pin: plan1, verdict: 'changes', family: 'gpt', independent });
  r.delivered(r.say('reviewer', 'The retry rule is missing.', 'planner', { cites: plan1 }), 'planner');
  const plan2 = r.add('planner', 'pin', {
    object: plan('2'),
    title: 'Plan',
    supersedes: plan1,
    publishers: [claude('planner')],
  });
  r.delivered(r.say('planner', 'Added the retry rule.', 'reviewer', { cites: plan2 }), 'reviewer');
  r.add('reviewer', 'verdict', { pin: plan2, verdict: 'approve', family: 'gpt', independent });
  const start = r.say('reviewer', 'Implement plan r2.', 'builder', { cites: plan2 });
  const waiting = r.delivery(start, 'builder', 'waiting');
  const stop = r.add('room', 'stop', { member: 'builder', delivery: waiting, pin: plan2, cause: start });
  r.status('hold', { reason: 'start_implementing', cause: stop });
  const at = { plan1, plan2, ask, start, stop };
  if (until === 'stop') return { ...r, at };

  r.status('hold_ended', { tap: 'go', cause: stop }, 'owner');
  r.status('member_started', { handle: 'builder', started: true, cause: stop });
  r.delivered(start, 'builder');
  if (until === 'go') return { ...r, at };

  r.member('codereview', SESSIONS.codereview, gpt);
  const repository = 'example/app';
  const commit = r.add('builder', 'pin', {
    object: { type: 'commit', repository, sha: SHA_1 },
    title: 'Retry rule',
    publishers: [claude('builder')],
  });
  r.delivered(r.say('builder', 'Built. Please review the commit.', 'codereview', { cites: commit }), 'codereview');
  r.add('codereview', 'verdict', { pin: commit, verdict: 'approve', family: 'gpt', independent });
  r.delivered(r.say('codereview', 'Approved.', 'builder', { cites: commit }), 'builder');
  r.add('builder', 'pin', {
    object: { type: 'pr', repository, number: 31, head: SHA_1 },
    title: 'Add the retry rule',
    publishers: [claude('builder')],
  });
  r.status('pull_request', { repository, number: 31, head: SHA_1, state: 'open', gate: 'changes requested' });
  return { ...r, at };
}
