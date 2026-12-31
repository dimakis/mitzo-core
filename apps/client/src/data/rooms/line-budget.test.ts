// The room view's line budget (docs/rooms.md section 8.2, rule B3): 1,500
// lines of code. Raising the number is a reviewed change the owner approves.
// Blank lines, comments, style sheets, tests and test fixtures do not count.

import { readdirSync, readFileSync } from 'node:fs';
import { expect, it } from 'vitest';

const BUDGET = 1_500;

const isView = (path: string) =>
  /(^|\/)rooms\/|(^|\/)Rooms?\.tsx$/.test(path) &&
  /\.tsx?$/.test(path) &&
  !/\.test\.tsx?$|\/test-fixtures\.ts$/.test(path);

it('the room view stays inside its line budget', () => {
  // Tests run from apps/client (the vitest root).
  const files = readdirSync('src', { recursive: true, encoding: 'utf8' })
    .map((f) => f.replaceAll('\\', '/'))
    .filter(isView);
  expect(files).toContain('data/rooms/room.ts');
  const lines = files.flatMap((f) => readFileSync(`src/${f}`, 'utf8').split('\n'));
  const code = lines.filter((l) => !/^\s*($|\/\/|\/\*|\*|\{\/\*)/.test(l));
  expect(code.length).toBeLessThanOrEqual(BUDGET);
});
