// A chat's history in a few lines: each call adds the kernel events that
// would have written it, in the shapes the client's own tests use.

import type { Mode } from '../src/data/chat/model';
import { assistant, opening, prompt, proposed } from '../src/data/chat/test-fixtures';
import type { KnownEventType } from '../src/data/events';
import { TOOLS } from '../src/data/open/test-fixtures';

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
}

export const MINUTE = 60_000;
export const HOUR = 60 * MINUTE;
export const DAY = 24 * HOUR;

/** How long an approval waits for the owner before it expires. */
const APPROVAL_MS = 12 * HOUR;

/** A call the agent makes, as Mitzo's own tool if the manifests have it and the harness's if not. */
export const call = (op: string, turn: string, tool: string, args: unknown) =>
  proposed(op, turn, tool, args, TOOLS.some((t) => t.name === tool) ? 'kernel' : 'native');

/** A call that waits for the owner, from `at` on. */
export const awaiting = (op: string, approval: string, at: number) => ({
  op,
  approval,
  expires_at: at + APPROVAL_MS,
  shown: [op],
});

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

  private propose(tool: string, args: unknown): string {
    const op = `g1.${++this.ops}`;
    this.add('op.proposed', call(op, this.turn, tool, args));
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
    return this.add('op.awaiting_approval', awaiting(op, String(this.ops), this.at));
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
