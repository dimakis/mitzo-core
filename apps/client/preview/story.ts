// A chat's history in a few lines: each call adds the kernel events that
// would have written it, in the shapes the client's own tests use.

import type { Mode } from '../src/data/chat/model';
import type { Reaction } from '../src/data/chat/reactions';
import { assistant, opening, prompt, proposed } from '../src/data/chat/test-fixtures';
import type { KnownEventType } from '../src/data/events';

/** One event before the gateway gives it a cursor. */
export interface Step {
  /** Milliseconds since the Unix epoch. */
  at: number;
  /** Absent on an event of the whole installation. */
  session?: string;
  type: KnownEventType;
  data: Record<string, unknown>;
  /** The command that made it: `gw.<message>.<n>` for a message the gateway sent. */
  command?: string;
  /** The owner's reaction to the message it is. */
  reaction?: Reaction;
}

export const MINUTE = 60_000;
export const HOUR = 60 * MINUTE;
export const DAY = 24 * HOUR;

/** How long an approval waits for the owner before it expires. */
const APPROVAL_MS = 12 * HOUR;

/** A turn's or a steer's ID, in the kernel's form. */
export const turnId = (session: string, n: number) =>
  `${session}${String(n).padStart(4, '0')}`.padStart(32, '0');

export class Story {
  readonly steps: Step[] = [];
  private turns = 0;
  private ops = 0;
  private turn = '';
  private at = 0;

  constructor(
    readonly session: string,
    private readonly now: number,
  ) {}

  /** What follows happened this long ago, a few seconds apart. */
  ago(ms: number): this {
    this.at = this.now - ms;
    return this;
  }

  add(type: KnownEventType, data: Record<string, unknown> = {}): this {
    this.steps.push({ at: this.at, session: this.session, type, data });
    this.at += 4_000;
    return this;
  }

  open(mode: Mode, budget = 100): this {
    return this.add('session.opening', opening(mode))
      .add('session.open', { instance: 1 })
      .add('budget.session', { value: budget });
  }

  /** The owner's message, or a service's, as the start of a turn. */
  ask(text: string, origin = 'owner'): this {
    this.turn = turnId(this.session, ++this.turns);
    return this.add('turn.started', prompt(this.turn, text, origin));
  }

  say(text: string): this {
    return this.add('turn.content', assistant(this.turn, text));
  }

  /** The owner reacted to what the agent said. */
  reactedTo(text: string, reaction: Reaction): this {
    const said = this.steps.find((s) => (s.data.content as { body?: string } | undefined)?.body === text);
    if (!said) throw new Error('nothing says that');
    said.reaction = reaction;
    return this;
  }

  private propose(tool: string, args: unknown): string {
    const op = `g1.${++this.ops}`;
    this.add('op.proposed', proposed(op, this.turn, tool, args));
    return op;
  }

  /** A tool call that ran. */
  tool(tool: string, args: unknown, result: unknown): this {
    const op = this.propose(tool, args);
    return this.add('op.dispatching', { op }).add('op.completed', { op, content: { result } });
  }

  /** A tool call that is running now. */
  running(tool: string, args: unknown): this {
    return this.add('op.dispatching', { op: this.propose(tool, args) });
  }

  /** A tool call that waits for the owner. */
  waits(tool: string, args: unknown): this {
    const op = this.propose(tool, args);
    return this.add('op.awaiting_approval', {
      op,
      approval: String(this.ops),
      expires_at: this.at + APPROVAL_MS,
      shown: [op],
    });
  }

  /** A tool call that ended another way. */
  tried(tool: string, args: unknown, type: KnownEventType, data: Record<string, unknown>): this {
    return this.add(type, { op: this.propose(tool, args), ...data });
  }

  end(reason = 'completed'): this {
    return this.add('turn.ended', { turn: this.turn, reason });
  }

  spent(requests: number): this {
    return this.add('budget.count', { session_count: requests });
  }
}
