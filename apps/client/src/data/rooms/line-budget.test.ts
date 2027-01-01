// The room view has no line limit: the owner's decision of 2026-12-31
// (docs/rooms.md section 8.2, rule B3). This is the limit he can turn on: set
// ROOM_VIEW_LINE_BUDGET to a number of lines of code, and the test holds the
// view to it. Blank lines, comments, style sheets, tests and test fixtures do
// not count.

import { readdirSync, readFileSync } from 'node:fs';
import { expect, it } from 'vitest';

const LIMIT = process.env.ROOM_VIEW_LINE_BUDGET;

/** Anything with "room" in its path, so a file under a new name counts too. */
const isView = (path: string) =>
  /room/i.test(path) &&
  /\.tsx?$/.test(path) &&
  !/\.test\.tsx?$|\/test-fixtures\.ts$/.test(path);

it.skipIf(!LIMIT)('the room view stays inside the line limit that is set', () => {
  // Tests run from apps/client (the vitest root).
  const files = readdirSync('src', { recursive: true, encoding: 'utf8' })
    .map((f) => f.replaceAll('\\', '/'))
    .filter(isView);
  expect(files).toContain('data/rooms/room.ts');
  const lines = files.flatMap((f) => readFileSync(`src/${f}`, 'utf8').split('\n'));
  const code = lines.filter((l) => !/^\s*($|\/\/|\/\*|\*|\{\/\*)/.test(l));
  // A limit that is not a number fails here: nothing is under it.
  expect(code.length).toBeLessThanOrEqual(Number(LIMIT));
});
