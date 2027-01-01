// The transcript's rows with neighbouring tool calls gathered into one
// "Activity", as today's lib/groupActivityRows.ts gathers them: only calls of
// the same turn, and never across anything the owner sees between them.

import { opStatusText } from '../../data/chat/describe';
import type { OpStatus, TranscriptItem } from '../../data/chat/model';

export type OpItem = Extract<TranscriptItem, { kind: 'op' }>;

export type Row =
  | { type: 'item'; key: string; item: Exclude<TranscriptItem, { kind: 'op' }> }
  | {
      type: 'activity';
      key: string;
      ops: OpItem[];
      /** Assistant text came after it in its turn, so it folds away. */
      replied: boolean;
    };

/** Rows that show nothing: they do not come between two tool calls. */
function invisible(item: TranscriptItem): boolean {
  if (item.kind === 'turn_end') return item.reason === 'completed';
  if (item.kind !== 'content') return false;
  return (
    item.contentKind === 'usage' ||
    (item.contentKind === 'assistant' && typeof item.body === 'string' && !item.body.trim()) ||
    // A tool call's own output belongs to its operation's row.
    (item.op !== undefined &&
      (item.contentKind === 'tool_use' || item.contentKind === 'tool_result'))
  );
}

export function groupActivity(items: TranscriptItem[]): Row[] {
  const rows: Row[] = [];
  for (const item of items) {
    if (invisible(item)) continue;
    const last = rows.at(-1);
    if (item.kind !== 'op') {
      rows.push({ type: 'item', key: item.key, item });
    } else if (last?.type === 'activity' && last.ops[0].turn === item.turn) {
      last.ops.push(item);
    } else {
      rows.push({ type: 'activity', key: item.key, ops: [item], replied: false });
    }
  }
  const replied = new Set<string>();
  for (let i = rows.length - 1; i >= 0; i--) {
    const row = rows[i];
    if (row.type === 'activity') {
      const { turn } = row.ops[0];
      row.replied = turn !== undefined && replied.has(turn);
    } else if (row.item.kind === 'content' && row.item.contentKind === 'assistant') {
      replied.add(row.item.turn);
    }
  }
  return rows;
}

export type Tone = 'pending' | 'done' | 'error' | 'interrupted' | 'waiting';

/**
 * How a call is drawn. An approval nobody answered is quiet, as today; a
 * refusal is not. A reconciled call is quiet too, never done: the kernel may
 * have settled it as failed, and the transcript is not told which.
 */
export function opTone(op: OpItem): Tone {
  switch (op.status) {
    case 'proposed':
    case 'dispatching':
      return 'pending';
    case 'awaiting_approval':
      return 'waiting';
    case 'completed':
      return 'done';
    case 'denied':
      return op.reason === 'expired' ? 'interrupted' : 'error';
    case 'failed':
    case 'outcome_unknown':
      return 'error';
    default:
      return 'interrupted';
  }
}

/** Any other status says less than these would: only the kernel's words are right for it. */
const COMMAND: Partial<Record<OpStatus, string>> = {
  proposed: 'Running command',
  dispatching: 'Running command',
  awaiting_approval: 'Command waiting for you',
  completed: 'Command completed',
  failed: 'Command failed',
  interrupted: 'Command interrupted',
};

/** The tool's name in words: an MCP tool's own name, `CamelCase` and `snake_case` split. */
function toolWords(tool: string): string {
  if (tool === 'WebSearch') return 'Web search';
  if (tool === 'WebFetch') return 'Website read';
  const own = tool.split('__').at(-1) || tool;
  if (own === 'exec_command') return 'Run command';
  if (own === 'write_stdin') return 'Check command output';
  return own.replace(/([a-z])([A-Z])/g, '$1 $2').replaceAll('_', ' ');
}

/** What the folded activity says about its latest call. Arguments that are JSON stay inside. */
export function activityPreview(op: OpItem, summary: string): string {
  if (op.tool === 'Bash') {
    return COMMAND[op.status] ?? `Command: ${lowerFirst(opStatusText(op))}`;
  }
  const name = toolWords(op.tool);
  const input = summary.trim();
  return input && !/^[{[]/.test(input) ? `${name} · ${input.slice(0, 160)}` : name;
}

const lowerFirst = (s: string) => s.charAt(0).toLowerCase() + s.slice(1);

/** The calls that did not simply finish, counted by what the kernel says of them. */
export function activityCounts(ops: OpItem[]): { quiet: string[]; errors: string[] } {
  const count = (test: (op: OpItem) => boolean, word: string) => {
    const n = ops.filter(test).length;
    return n > 0 ? [`${n} ${word}`] : [];
  };
  return {
    quiet: [
      ...count((op) => op.status === 'interrupted', 'interrupted'),
      ...count((op) => op.status === 'cancelled', 'cancelled'),
      ...count((op) => op.status === 'denied' && op.reason === 'expired', 'expired'),
      ...count((op) => op.status === 'reconciled', 'reconciled'),
      ...count((op) => op.status === 'unknown_acknowledged', 'outcome unknown, acknowledged'),
    ],
    errors: [
      ...count((op) => op.status === 'failed', 'failed'),
      ...count((op) => op.status === 'denied' && op.reason !== 'expired', 'denied'),
      ...count((op) => op.status === 'outcome_unknown', 'outcome unknown'),
    ],
  };
}
