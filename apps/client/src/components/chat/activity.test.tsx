// The transcript's tool activity: which calls are gathered, what the folded
// line says of them, and what a call opens to.

import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it } from 'vitest';
import type { TranscriptItem } from '../../data/chat/model';
import { useChat } from '../../data/chat/store';
import { CHAT_RESET, TURN_1, TURN_2 } from '../../data/chat/test-fixtures';
import { activityCounts, activityPreview, groupActivity, opTone, type OpItem } from './activity';
import { AgentActivity } from './AgentActivity';
import { ToolPill } from './ToolPill';
import { inputDetail, resultText, summarizeToolInput } from './toolText';

let made = 0;
const op = (over: Partial<OpItem> = {}): OpItem => {
  made += 1;
  return {
    kind: 'op',
    key: `k${made}`,
    op: `g1.${made}`,
    turn: TURN_1,
    tool: 'Bash',
    native: true,
    effectful: true,
    arguments: { command: 'ls -la' },
    status: 'completed',
    at: 0,
    ...over,
  };
};
const content = (contentKind: string, body: unknown, over = {}): TranscriptItem => {
  made += 1;
  return { kind: 'content', key: `k${made}`, turn: TURN_1, contentKind, body, at: 0, ...over };
};
const shape = (items: TranscriptItem[]) =>
  groupActivity(items).map((r) =>
    r.type === 'activity' ? `${r.ops.length} calls${r.replied ? ', replied' : ''}` : r.item.kind,
  );

afterEach(() => useChat.setState({ ...CHAT_RESET }));

describe('gathering tool calls', () => {
  it('neighbouring calls are one activity, through output that shows nothing', () => {
    const one = op();
    expect(
      shape([
        one,
        content('tool_use', {}, { op: one.op }),
        content('tool_result', 'out', { op: one.op }),
        content('usage', { tokens: 1 }),
        content('assistant', '  '),
        op(),
      ]),
    ).toEqual(['2 calls']);
  });

  it('text between two calls keeps them apart, and only later text counts as the reply', () => {
    expect(shape([op(), content('assistant', 'Looking'), op()])).toEqual([
      '1 calls, replied',
      'content',
      '1 calls',
    ]);
  });

  it('calls of different turns are never gathered, nor folded by another turn’s reply', () => {
    expect(
      shape([op(), op({ turn: TURN_2 }), content('assistant', 'Done', { turn: TURN_2 })]),
    ).toEqual(['1 calls', '1 calls, replied', 'content']);
  });

  it('a write made while no turn ran is no turn’s, and no reply folds it', () => {
    expect(
      shape([op(), op({ turn: undefined, write: true }), content('assistant', 'Done')]),
    ).toEqual(['1 calls, replied', '1 calls', 'content']);
  });

  it('a turn that completed shows no row, and one that did not does', () => {
    const end = (reason: string): TranscriptItem => {
      made += 1;
      return { kind: 'turn_end', key: `k${made}`, turn: TURN_1, reason, at: 0 };
    };
    expect(shape([op(), end('completed')])).toEqual(['1 calls']);
    expect(shape([op(), end('cancelled')])).toEqual(['1 calls', 'turn_end']);
  });

  it('content of a kind this version does not know, or with no operation, keeps its row', () => {
    expect(shape([content('hologram', {}), content('tool_result', 'orphan')])).toEqual([
      'content',
      'content',
    ]);
  });
});

describe('what the folded activity says', () => {
  it('names a command by what became of it, never as finished when that is not known', () => {
    const says = (over: Partial<OpItem>) => activityPreview(op(over), 'ls -la');
    expect(says({ status: 'dispatching' })).toBe('Running command');
    expect(says({ status: 'awaiting_approval' })).toBe('Command waiting for you');
    expect(says({})).toBe('Command completed');
    expect(says({ status: 'failed' })).toBe('Command failed');
    expect(says({ status: 'outcome_unknown', reason: 'instance_lost' })).toMatch(
      /^Command: outcome unknown/,
    );
    expect(says({ status: 'denied', reason: 'owner' })).toMatch(/^Command: denied/);
    expect(says({ status: 'cancelled' })).toBe('Command: cancelled');
    // Settled by the kernel as completed or as failed: the transcript is not told which.
    expect(says({ status: 'reconciled' })).toBe('Command: reconciled');
    expect(says({ status: 'unknown_acknowledged' })).toBe(
      'Command: outcome unknown, acknowledged',
    );
  });

  it('names any other tool in words, with its argument unless that is JSON', () => {
    expect(activityPreview(op({ tool: 'Read' }), 'src/main.rs')).toBe('Read · src/main.rs');
    expect(activityPreview(op({ tool: 'mcp__tracker__find_open_items' }), '{"q":1}')).toBe(
      'find open items',
    );
  });

  it('counts what did not simply finish; an approval nobody answered is not an error', () => {
    const ops = [
      op(),
      op({ status: 'failed' }),
      op({ status: 'failed' }),
      op({ status: 'denied', reason: 'expired' }),
      op({ status: 'denied', reason: 'owner' }),
      op({ status: 'cancelled' }),
      op({ status: 'outcome_unknown' }),
      op({ status: 'interrupted' }),
      op({ status: 'reconciled' }),
      op({ status: 'unknown_acknowledged' }),
    ];
    expect(activityCounts(ops)).toEqual({
      quiet: [
        '1 interrupted',
        '1 cancelled',
        '1 expired',
        '1 reconciled',
        '1 outcome unknown, acknowledged',
      ],
      errors: ['2 failed', '1 denied', '1 outcome unknown'],
    });
    expect(ops.map(opTone)).toEqual([
      'done',
      'error',
      'error',
      'interrupted',
      'error',
      'interrupted',
      'error',
      'interrupted',
      'interrupted',
      'interrupted',
    ]);
  });
});

describe('the activity row', () => {
  const header = () => screen.getByRole('button', { name: /^Activity:/ });

  it('is open while the agent works, folds at its reply, and keeps the owner’s choice', async () => {
    const ops = [op(), op({ status: 'dispatching' })];
    const { rerender } = render(<AgentActivity session="1" ops={ops} replied={false} />);
    expect(header()).toHaveAttribute('aria-expanded', 'true');
    expect(header()).toHaveAccessibleName('Activity: Running command · Running');
    await userEvent.click(header());
    expect(header()).toHaveAttribute('aria-expanded', 'false');
    // Another call does not open it again.
    rerender(<AgentActivity session="1" ops={[...ops, op()]} replied={false} />);
    expect(header()).toHaveAttribute('aria-expanded', 'false');

    rerender(<AgentActivity session="1" ops={ops} replied />);
    expect(header()).toHaveAttribute('aria-expanded', 'false');
    await userEvent.click(header());
    expect(header()).toHaveAttribute('aria-expanded', 'true');
  });

  it('gives focus to its header when a reply folds the call that had it', async () => {
    const ops = [op()];
    const { rerender } = render(<AgentActivity session="1" ops={ops} replied={false} />);
    await userEvent.click(screen.getByRole('button', { name: /^Bash/ }));
    rerender(<AgentActivity session="1" ops={ops} replied />);
    expect(screen.queryByRole('button', { name: /^Bash/ })).toBeNull();
    expect(header()).toHaveFocus();
  });

  it('keeps "Ask again" outside the fold, so an expired approval is never hidden', () => {
    render(
      <AgentActivity
        session="1"
        ops={[op(), op({ tool: 'Write', status: 'denied', reason: 'expired' })]}
        replied
      />,
    );
    expect(header()).toHaveAttribute('aria-expanded', 'false');
    expect(screen.getByText('Write: Expired, not answered.')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Ask again' })).toBeEnabled();
  });
});

describe('one tool call', () => {
  const open = async (item: OpItem) => {
    render(<ToolPill op={item} />);
    const button = screen.getByRole('button', { expanded: false });
    await userEvent.click(button);
    return button;
  };

  it('a finished call shows no status, and any other is in the kernel’s words', () => {
    const { rerender } = render(<ToolPill op={op()} />);
    expect(screen.getByRole('button')).toHaveTextContent(/^Bash\s*ls -la$/);
    rerender(<ToolPill op={op({ status: 'failed' })} />);
    expect(screen.getByRole('button')).toHaveTextContent('Failed');
  });

  it('a command opens to its command and its result', async () => {
    await open(op({ result: [{ type: 'text', text: 'total 0' }] }));
    expect(screen.getByText('Command')).toBeInTheDocument();
    expect(screen.getByText('Result')).toBeInTheDocument();
    expect(screen.getByText('total 0')).toBeInTheDocument();
  });

  it('an edit opens to what it takes out and what it puts in', async () => {
    await open(
      op({
        tool: 'Edit',
        arguments: { file_path: 'notes.txt', old_string: 'before', new_string: 'after' },
      }),
    );
    expect(screen.getByRole('group', { name: 'Removed' })).toHaveTextContent('before');
    expect(screen.getByRole('group', { name: 'Added' })).toHaveTextContent('after');
  });

  it('shows the arguments its form has no place for', async () => {
    const edit = { file_path: 'notes.txt', old_string: 'a', new_string: 'b', replace_all: true };
    await open(op({ tool: 'Edit', arguments: edit }));
    const other = screen.getByRole('region', { name: 'Other input' });
    expect(within(other).getByText('Replace all').nextSibling).toHaveTextContent('true');
    expect(other).not.toHaveTextContent('notes.txt');
  });

  it('JSON reads as fields, page by page, or raw; a long number keeps its digits', async () => {
    const list = Array.from({ length: 12 }, (_, i) => `entry ${i + 1}`);
    await open(
      op({
        tool: 'mcp__tracker__find',
        arguments: { query: 'open' },
        result: `{"itemId":12345678901234567890,"entries":${JSON.stringify(list)}}`,
      }),
    );
    const result = screen.getByRole('region', { name: 'Result' });
    expect(result).toHaveTextContent('12345678901234567890');
    await userEvent.click(within(result).getByRole('button', { name: 'Entries 12 items' }));
    expect(within(result).getByText('entry 10')).toBeInTheDocument();
    expect(within(result).queryByText('entry 11')).toBeNull();
    await userEvent.click(within(result).getByRole('button', { name: 'Show more (2 remaining)' }));
    expect(within(result).getByText('entry 12')).toBeInTheDocument();
    await userEvent.click(within(result).getByRole('button', { name: 'Raw' }));
    expect(result).toHaveTextContent('{"itemId":12345678901234567890,');
  });

  it('says so when this reader may not see the input', async () => {
    await open(op({ arguments: undefined }));
    expect(screen.getByText('Input not shown to this reader.')).toBeInTheDocument();
  });

  it('markup in a result is shown as text', async () => {
    await open(op({ result: '<img src=x onerror=alert(1)>' }));
    expect(screen.getByText('<img src=x onerror=alert(1)>')).toBeInTheDocument();
    expect(document.querySelector('img')).toBeNull();
  });
});

describe('a tool’s input and result as text', () => {
  it('summarises the tools it knows, and shows anything else as it is', () => {
    expect(summarizeToolInput('Write', { file_path: 'a.txt', content: 'four' })).toBe(
      'a.txt (4 chars)',
    );
    expect(summarizeToolInput('Grep', { pattern: 'todo' })).toBe('/todo/ in workspace');
    expect(summarizeToolInput('Bash', { script: 'ls' })).toBe('{"script":"ls"}');
    expect(summarizeToolInput('Bash', undefined)).toBe('');
  });

  it('an input not in its tool’s shape is not guessed at', () => {
    expect(inputDetail('Bash', { command: ['ls'] })).toBeUndefined();
    expect(inputDetail('Edit', { old_string: 'a' })).toBeUndefined();
    expect(inputDetail('Write', { file_path: 'a.txt', content: 4 })).toBeUndefined();
    expect(inputDetail('constructor', { file_path: 'a.txt' })).toBeUndefined();
    expect(inputDetail('Read', 'src/a.py')).toBeUndefined();
    expect(inputDetail('Read', { file_path: 'src/a.py' })).toEqual({
      type: 'read',
      path: 'src/a.py',
      language: 'python',
    });
  });

  it('joins text blocks, and keeps a mixed result whole', () => {
    expect(
      resultText([
        { type: 'text', text: 'one' },
        { type: 'text', text: 'two' },
      ]),
    ).toBe('one\ntwo');
    expect(resultText([{ type: 'text', text: 'one' }, { type: 'image' }])).toContain('image');
    expect(resultText([])).toBe('[]');
  });
});
