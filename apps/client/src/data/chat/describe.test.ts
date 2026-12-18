// Every reason the chat screens show has text, read from the kernel's closed
// lists in schemas/client/v1, so a new reason fails here until it has words.

import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import {
  DENY_REASONS,
  DISCARD_CAUSES,
  noticeText,
  steerSentence,
  STOP_CAUSES,
  TURN_END_REASONS,
  UNAVAILABLE_REASONS,
  UNKNOWN_REASONS,
} from './describe';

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
