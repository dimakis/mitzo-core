// The work items and documents of the preview, on the Work tab's own stub.
// Everything here is made up.

import {
  createWorkStub,
  type StubArtifact,
  type StubItem,
  type WorkStub,
} from '../../src/data/work/stub';

const ITEMS: StubItem[] = [
  {
    id: 'outcome-1',
    summary: 'Importing a big folder takes seconds, not minutes',
    workLevel: 'outcome',
    intent: 'Anyone can add ten years of photos in one go, without leaving the app open overnight.',
    rationale: 'It is the first thing a new user does, and the slowest.',
    acceptanceCriteria: [
      '12,000 photos import in under 30 seconds',
      'A stopped import goes on where it stopped',
    ],
  },
  {
    id: 'outcome-1-feature-1',
    parentId: 'outcome-1',
    summary: 'Save photos in batches',
    workLevel: 'feature',
    intent: 'Write 500 photos at a time, with an index for the duplicate check.',
    acceptanceCriteria: [
      'The sample folder imports in under 30 seconds',
      'Duplicates are still skipped',
    ],
  },
  {
    id: 'outcome-1-feature-1-slice-1',
    parentId: 'outcome-1-feature-1',
    summary: 'Batch the save',
    workLevel: 'slice',
    intent: 'One call for each batch.',
  },
  {
    id: 'outcome-1-feature-1-slice-2',
    parentId: 'outcome-1-feature-1',
    summary: 'Index the folder and the date',
    workLevel: 'slice',
    intent: 'Add the index to the development database, measure, then ask about the live one.',
    acceptanceCriteria: ['The duplicate check reads the index', 'The migration can be undone'],
  },
  {
    id: 'outcome-1-feature-2',
    parentId: 'outcome-1',
    summary: 'Go on after a stop',
    workLevel: 'feature',
    status: 'acknowledged',
    intent: 'Remember the last batch that was saved.',
  },
  {
    id: 'outcome-2',
    summary: 'A vegetable garden that feeds us in August',
    workLevel: 'outcome',
    intent: 'Two beds, planted in time.',
  },
  { id: 'outcome-2-task-1', parentId: 'outcome-2', summary: 'Buy seed and canes', status: 'completed' },
  { id: 'outcome-2-task-2', parentId: 'outcome-2', summary: 'Sow the tomatoes indoors', status: 'snoozed' },
];

const PLAN = `# Index the folder and the date

Every save looks for a photo with the same folder and date. Without an index,
that reads the whole table.

## Steps

1. Add the index on the development database.
2. Import the sample folder, and write the times below.
3. Ask before the live database.

## Times

| Run | Read | Save | Total |
|---|---:|---:|---:|
| Before | 11.2 s | 221.8 s | 233.0 s |
| In batches | 11.1 s | 64.0 s | 75.1 s |
| With the index | 11.1 s | 7.9 s | 19.0 s |

\`\`\`sql
CREATE INDEX CONCURRENTLY photos_folder_taken_at
ON photos (folder_id, taken_at);
\`\`\`
`;

/** Longer than one read, so that the reader asks for the rest. */
const LOG = Array.from(
  { length: 2_400 },
  (_, i) => `batch ${String(i + 1).padStart(4, '0')}  500 photos saved  ${7 + (i % 9) / 10} ms`,
).join('\n');

/** An artifact's ID, in the service's form. */
const artifactId = (n: number) => String(n).padStart(32, '0');

const ARTIFACTS: StubArtifact[] = [
  {
    id: artifactId(1),
    itemId: 'outcome-1-feature-1-slice-2',
    filename: 'index-plan.md',
    title: 'Plan: the import index',
    content: PLAN,
  },
  {
    id: artifactId(2),
    itemId: 'outcome-1-feature-1-slice-2',
    filename: 'timings.csv',
    title: 'Import timings',
    content: 'run,read_s,save_s\nbefore,11.2,221.8\nbatches,11.1,64.0\nindex,11.1,7.9\n',
  },
  {
    id: artifactId(3),
    itemId: 'outcome-1-feature-1',
    filename: 'import.log',
    title: 'Log of the sample import',
    content: LOG,
  },
];

export function everydayWork(): WorkStub {
  const stub = createWorkStub({ items: ITEMS, artifacts: ARTIFACTS });
  const { update } = stub.write;
  update('outcome-1-feature-1-slice-1', 'Saved in batches of 500. The tests pass.', 'completed');
  update('outcome-1-feature-1-slice-2', 'The plan is attached. The index waits for an approval in the chat.');
  update('outcome-1-feature-1', 'The sample folder went from 233 to 75 seconds with batches alone.');
  return stub;
}

export const noWork = (): WorkStub => createWorkStub();
