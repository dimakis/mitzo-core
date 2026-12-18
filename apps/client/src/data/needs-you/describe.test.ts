// Every kind of item, every reason a model-access item carries and every
// command an item can name has words, checked against the kernel's closed
// lists in schemas/client/v1 where they are there.

import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import { ACCESS_REASONS, COMMAND_LABELS, itemSentence, KIND_TITLES, kindTitle } from './describe';
import { approvalItem } from './test-fixtures';

const schema = (name: string) =>
  JSON.parse(readFileSync(resolve(process.cwd(), `../../schemas/client/v1/${name}`), 'utf8'));

describe('needs-you words', () => {
  it('one title for each kind the gateway sends (needs_you::ItemKind)', () => {
    expect(Object.keys(KIND_TITLES)).toEqual([
      'approval_waiting',
      'approval_expired',
      'outcome_unknown',
      'recovery_hold',
      'session_unavailable',
      'cannot_take_turn',
      'model_access',
      'daily_cap',
      'storage_near_bound',
      'self_test_failed',
    ]);
  });

  it('model access: every budget and upstream refusal the item carries', () => {
    const common = schema('common.schema.json');
    const upstream: string[] = common.$defs.upstream_refusal.enum;
    expect(Object.keys(ACCESS_REASONS).sort()).toEqual(['session_budget', ...upstream].sort());
  });

  it('every command label is a kernel command', () => {
    const methods = JSON.stringify(schema('command.schema.json'));
    for (const m of Object.keys(COMMAND_LABELS)) expect(methods).toContain(`"${m}"`);
  });

  it('an unknown kind is named, never blank', () => {
    expect(kindTitle('from_the_future')).toContain('from_the_future');
    expect(itemSentence({ ...approvalItem(), kind: 'from_the_future' })).toContain(
      'from_the_future',
    );
  });
});
