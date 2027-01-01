// Every reason the chat screens show has text, read from the kernel's closed
// lists in schemas/client/v1, so a new reason fails here until it has words.

import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import {
  budgetText,
  DENY_REASONS,
  DISCARD_CAUSES,
  describeStop,
  inFlightText,
  messageSentence,
  noticeText,
  pendingSentence,
  steerSentence,
  STOP_CAUSES,
  TURN_END_REASONS,
  UNAVAILABLE_REASONS,
  UNKNOWN_REASONS,
} from './describe';
import type { ChatSession, TranscriptItem } from './model';
import type { Hold, OutboxMessage, PendingMessage, StopAnswer, StopCommand } from './outbox';

// Tests run from apps/client (the vitest root); the repository is two up.
const common = JSON.parse(
  readFileSync(resolve(process.cwd(), '../../schemas/client/v1/common.schema.json'), 'utf8'),
);

describe('closed lists the chat shows', () => {
  it.each([
    ['stop_cause', STOP_CAUSES],
    ['unavailable_reason', UNAVAILABLE_REASONS],
    ['turn_end_reason', TURN_END_REASONS],
    ['deny_reason', DENY_REASONS],
    ['discard_cause', DISCARD_CAUSES],
    ['unknown_reason', UNKNOWN_REASONS],
  ])('%s: every value has text, and no text is for a value that is not', (name, table) => {
    const values: string[] = common.$defs[name].enum;
    expect(values.length).toBeGreaterThan(0);
    expect(Object.keys(table).sort()).toEqual([...values].sort());
  });

  it('an unknown value is named, never blank', () => {
    expect(noticeText('session.stopping', 'from_the_future')).toContain('from_the_future');
    expect(steerSentence('discarded', 'toString')).toContain('toString');
  });
});

describe('a budget, in words', () => {
  it.each([
    [{ budget: 64, spent: 12 }, '12 of 64 requests used'],
    [{ budget: 1, spent: 0 }, '0 of 1 request used'],
    [{ budget: 64 }, 'Budget 64 requests, spent not known'],
    [{}, 'Budget not known'],
  ])('%j', (v, text) => {
    expect(budgetText(v as ChatSession['view'])).toBe(text);
  });
});

/** One of the owner's messages, with only what the sentence reads. */
const msg = (m: Record<string, unknown>): OutboxMessage =>
  ({ id: 'm1', session: '1', text: 'hello', seq: 1, rev: 1, as_turn: false, unsettled: false, ...m }) as
    OutboxMessage;

/** A pending message, with only what its sentence reads. */
const pending = (p: Record<string, unknown>): PendingMessage =>
  ({ id: 'm1', session: '1', text: 'hello', order: 1, ...p }) as PendingMessage;

describe("what became of the owner's messages", () => {
  it.each([
    [{ state: 'waiting', behind: { reason: 'queued' } }, 'Waiting to be sent.'],
    [
      { state: 'waiting', behind: { reason: 'queued' }, as_turn: true },
      'Not sent: the turn ended first. It goes as the next turn.',
    ],
    [
      { state: 'waiting', behind: { reason: 'earlier_message' } },
      'Waiting behind your earlier message.',
    ],
    [
      { state: 'waiting', behind: { reason: 'pending_steer' } },
      'Waiting behind your earlier message: the agent takes one steer at a time.',
    ],
    [
      { state: 'waiting', behind: { reason: 'turn' } },
      'Waiting for the current turn to end: it cannot take a message now.',
    ],
    [
      { state: 'waiting', behind: { reason: 'kernel', code: 'busy' } },
      'Waiting: the session is busy, and it is sent when it can take it.',
    ],
    [
      { state: 'waiting', behind: { reason: 'kernel', code: 'stale' } },
      'Waiting: the session changed as it was sent; it is sent again.',
    ],
    [
      { state: 'waiting', behind: { reason: 'kernel', code: 'steer_pending' } },
      'Waiting: your earlier steer has not been read yet.',
    ],
    [
      { state: 'waiting', behind: { reason: 'kernel', code: 'no_running_turn' } },
      'Waiting: the turn ended as it was sent; it goes as the next turn.',
    ],
    [
      { state: 'waiting', behind: { reason: 'gateway', code: 'store_unavailable' } },
      'Waiting: The gateway cannot reach its database.',
    ],
    [{ state: 'sending' }, 'Sending'],
    [
      { state: 'sending', lost: 'x' },
      'Sending: the answer was lost, so it is sent again. It cannot arrive twice.',
    ],
    [{ state: 'steered' }, 'Sent. The agent takes it at its next step.'],
    [{ state: 'sent', outcome: 'turn' }, 'Sent.'],
    [{ state: 'sent', outcome: 'taken' }, 'Read during this turn'],
    [{ state: 'sent', outcome: 'became_turn' }, 'Read. It is now the next turn.'],
    [{ state: 'sent', outcome: 'not_followed' }, 'Sent. The chat shows what became of it.'],
    [{ state: 'sent', outcome: 'discarded' }, 'Not read: the agent was restarted.'],
    [{ state: 'sent', outcome: 'delivery_unknown' }, 'The kernel restarted while sending.'],
    [
      { state: 'kept' },
      'Kept back by your stop. Send it, or take it back.',
    ],
    [
      { state: 'kept', unsettled: true },
      'Kept back by your stop. It may already have been sent: send it to settle it.',
    ],
    [{ state: 'refused', code: 'budget' }, 'Not sent: The budget does not allow this.'],
    [{ state: 'refused', code: 'no_effect' }, 'Not sent: the kernel had nothing to do with it.'],
    [{ state: 'taken_back' }, 'Taken back.'],
  ])('%j says "%s"', (m, sentence) => {
    expect(messageSentence(msg(m))).toBe(sentence);
  });

  it('an outcome this version does not know is named, never blank', () => {
    expect(messageSentence(msg({ state: 'sent', outcome: 'from_the_future' }))).toContain(
      'from_the_future',
    );
    expect(messageSentence(msg({ state: 'waiting', behind: { reason: 'kernel', code: 'zzz' } }))).toContain(
      'zzz',
    );
    expect(messageSentence(msg({ state: 'refused', code: 'zzz' }))).toContain('zzz');
  });

  it('a message this device has not yet handed over says what stopped it', () => {
    expect(pendingSentence(pending({}))).toBe('Sending');
    expect(pendingSentence(pending({ refusal: { source: 'network', code: 'unreachable' }, retries: true }))).toBe(
      'Not sent yet: Mitzo cannot reach the gateway. It is sent when the connection returns.',
    );
    expect(
      pendingSentence(pending({ refusal: { source: 'gateway', code: 'bad_request' }, retries: false })),
    ).toBe('Not sent: Mitzo sent something the gateway could not read.');
  });
});

/** A minimal chat: only what `inFlightText` reads. */
const chat = (items: TranscriptItem[], view: Record<string, unknown>): ChatSession =>
  ({
    view,
    items,
    openedBy: 'o',
    openedAt: 0,
    lastAt: 0,
    lastOwnerInputAt: 0,
    opRows: {},
    steerRows: {},
    inputRows: {},
    commandRows: {},
    opsAwaiting: 0,
    opsUnknown: 0,
    lastCursor: 'c',
  }) as unknown as ChatSession;

describe('what a waiting message waits on', () => {
  it('names the operation in flight, since when', () => {
    const op = { kind: 'op', status: 'dispatching', tool: 'Bash', at: 0 } as unknown as TranscriptItem;
    expect(inFlightText(chat([op], { state: 'open', turn: { turn: 't', state: 'running' } }), 90_000)).toBe(
      'The agent is running Bash, for 1 min.',
    );
    const waiting = { kind: 'op', status: 'awaiting_approval', tool: 'Bash', at: 0 } as unknown as TranscriptItem;
    expect(inFlightText(chat([waiting], { state: 'open' }), 30_000)).toBe(
      'The agent is running Bash, for less than a minute.',
    );
    // A turn with no operation running is still shown as work.
    expect(inFlightText(chat([], { state: 'open', turn: { turn: 't', state: 'running' } }), 0)).toBe(
      'The agent is working.',
    );
    // Nothing in flight: no line.
    expect(inFlightText(chat([{ kind: 'turn_end' } as unknown as TranscriptItem], { state: 'open' }), 0)).toBeNull();
    expect(inFlightText(undefined, 0)).toBeNull();
  });
});

/** A stop command for a session, with its answer. */
const command = (method: string, answer: StopAnswer): StopCommand => ({
  params: { id: 'c1', owner: 'o', generation: 1, command: { method, session: '1' } },
  answer,
});

/** A hold over one session, with only what its report reads. */
const hold = (h: Record<string, unknown>): Hold =>
  ({ session: '1', stop: 's1', placedAt: 1, commands: [], recorded: true, unconfirmed: false, ...h }) as unknown as Hold;

const admitted: StopAnswer = { answer: 'result', result: { answer: 'admitted', receipt: {} } };

describe('a stop and its hold, in words', () => {
  it('a plain stop that was taken says so once the turn has ended', () => {
    const report = describeStop(
      hold({ commands: [command('turn.cancel', admitted)] }),
      chat([], { state: 'open', turn: { turn: 't', state: 'ended' } }),
    );
    expect(report.lines).toEqual([
      'Held: nothing from other chats or services starts this chat, and your waiting messages are kept back, until you write or lift the hold.',
      'Stopped talking. Processes an interrupted tool started may still be running.',
    ]);
    expect(report).toMatchObject({ canComplete: false, refused: false, everything: false, complete: true });
  });

  it('while the turn still runs, it is stopping', () => {
    const report = describeStop(
      hold({ commands: [command('turn.cancel', admitted)] }),
      chat([], { state: 'open', turn: { turn: 't', state: 'running' } }),
    );
    expect(report.lines.at(-1)).toBe('Stopping the turn…');
    expect(report.complete).toBe(false);
  });

  it('a cancel of a turn that already ended says so', () => {
    const report = describeStop(
      hold({ commands: [command('turn.cancel', { answer: 'result', result: { answer: 'no_effect' } })] }),
      chat([], { state: 'open', turn: { turn: 't', state: 'ended' } }),
    );
    expect(report.lines).toContain('The turn had already ended: nothing was cancelled.');
    expect(report.complete).toBe(true);
  });

  it.each([
    [
      'has not been sent to the kernel',
      command('turn.cancel', { answer: 'none' }),
      'Stop incomplete: the cancel of the turn has not been sent to the kernel.',
    ],
    [
      'did not reach the kernel',
      command('turn.cancel', { answer: 'gateway', code: 'kernel_unreachable' }),
      'Stop incomplete: the cancel of the turn did not reach the kernel. The gateway cannot reach the kernel.',
    ],
  ])('a stop the kernel %s is incomplete and can be completed', (_name, c, line) => {
    const report = describeStop(hold({ commands: [c] }), chat([], { state: 'open', turn: { turn: 't', state: 'ended' } }));
    expect(report.lines).toContain(line);
    expect(report.canComplete).toBe(true);
    expect(report.complete).toBe(false);
  });

  it('a stop the kernel refused needs a new one', () => {
    const report = describeStop(
      hold({ commands: [command('turn.cancel', { answer: 'refused', refused: { code: 'busy' } })] }),
      chat([], { state: 'open', turn: { turn: 't', state: 'ended' } }),
    );
    expect(report.lines).toContain(
      'Stop incomplete: the kernel refused the cancel of the turn. The session is busy with something else.',
    );
    expect(report).toMatchObject({ canComplete: false, refused: true, complete: false });
  });

  it('a hold the gateway has not recorded is incomplete', () => {
    const report = describeStop(hold({ recorded: false }), undefined);
    expect(report.lines).toContain(
      'Stop incomplete: the hold is not recorded in the gateway’s store yet.',
    );
    expect(report.complete).toBe(false);
  });

  it('a stop that services have not confirmed says so until they do', () => {
    const chatNow = chat([], { state: 'open', turn: { turn: 't', state: 'ended' } });
    const line = 'Stop incomplete: services have not confirmed the hold.';
    const commands = [command('turn.cancel', admitted)];
    const early = describeStop(hold({ commands, unconfirmed: true }), chatNow);
    expect(early.lines).toContain(line);
    // There is nothing to send again: the gateway tells services by itself.
    expect(early).toMatchObject({ canComplete: false, refused: false, complete: false });
    const later = describeStop(hold({ commands }), chatNow);
    expect(later.lines).not.toContain(line);
    expect(later.complete).toBe(true);
    const everything = hold({ commands: [command('session.restart', admitted)], unconfirmed: true });
    expect(describeStop(everything, chat([], { state: 'quiesced' })).complete).toBe(false);
  });

  it('"Stop everything" says what it is waiting for, then that every process ended', () => {
    const restart = command('session.restart', admitted);
    const waiting = describeStop(hold({ commands: [restart] }), chat([], { state: 'open' }));
    expect(waiting.lines.at(-1)).toBe('Stopping: waiting for the kernel to show every process stopped.');
    expect(waiting.everything).toBe(true);
    expect(waiting.complete).toBe(false);
    const stopped = describeStop(hold({ commands: [restart] }), chat([], { state: 'quiesced' }));
    expect(stopped.lines.at(-1)).toBe('Stopped: the agent and every process it started have ended.');
    expect(stopped.complete).toBe(true);
  });
});
