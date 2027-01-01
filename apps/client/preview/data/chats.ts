// The chats and background runs of the preview. Everything here is made up.

import { DAY, HOUR, MINUTE, Story, type Step } from '../story';

/** What a call gives, and what the agent does then. */
export interface Outcome {
  result: string;
  reply: string;
  /** The call it makes after its reply, instead of ending the turn. */
  next?: PreviewCall;
}

export interface PreviewCall extends Outcome {
  tool: string;
  args: unknown;
}

export interface PreviewChat {
  id: string;
  name: string;
  /** Set on a service's background run, which Pipelines lists. */
  run?: { service: string };
  steps: Step[];
  /** What follows once its waiting tool call is approved. */
  approved?: Outcome;
  /** The call it makes for each new message, instead of the preview's made-up reply. */
  answers?: PreviewCall;
}

const LOOP = `export async function run(folder: Folder) {
  for (const photo of await folder.list()) {
    await store.save(photo);
  }
}`;

const TIMES = `12,480 photos
read   11.2 s
save  221.8 s
total 233.0 s`;

const FINDINGS = `Almost all the time goes into saving, **one photo at a time**:

| Step | Time | Share |
|---|---:|---:|
| Read | 11.2 s | 5% |
| Save | 221.8 s | 95% |

Two changes would fix it:

1. Save in batches of 500.
2. Add an index on the folder and the date, since every save looks for a duplicate.

\`\`\`ts
for (const batch of chunks(photos, 500)) {
  await store.saveAll(batch);
}
\`\`\`

Shall I do both?`;

const INDEXED = `The index is in place on the development database. The sample folder now imports in **19 seconds**, down from almost four minutes.

The migration is \`migrations/014_folder_index.sql\`. It is not on the live database yet.`;

const importer = (now: number): PreviewChat => ({
  id: '1',
  name: 'Speed up the importer',
  steps: new Story('1', now)
    .ago(52 * MINUTE)
    .open('agent', 200)
    .ask('The importer takes four minutes on a big folder. Can you find out why?')
    .say('I’ll read the import loop and time it on the sample folder.')
    .tool('Read', { file_path: 'src/import/run.ts' }, LOOP)
    .tool('Grep', { pattern: 'store.save', path: 'src' }, 'src/import/run.ts:3\nsrc/import/retry.ts:31')
    .tool('Bash', { command: 'npm run import -- --folder samples/large --time' }, TIMES)
    .say(FINDINGS)
    .end()
    .spent(9)
    .ago(6 * MINUTE)
    .ask('Yes, both. Use the development database first.')
    .say('The batches are in, and the tests pass. Now the index.')
    .tool(
      'Edit',
      {
        file_path: 'src/import/run.ts',
        old_string: '    await store.save(photo);',
        new_string: '    await store.saveAll(batch);',
      },
      'Edited src/import/run.ts',
    )
    .tool('Bash', { command: 'npm test -- import' }, '✓ imports a folder (212 ms)\n✓ skips duplicates (48 ms)\n\n2 passed')
    .waits('Bash', {
      command: 'psql photos_dev -f migrations/014_folder_index.sql',
      description: 'Add the index to the development database',
    })
    .spent(17).steps,
  approved: { result: 'CREATE INDEX\nTime: 1840.221 ms', reply: INDEXED },
});

/** Each of the owner's messages in the garden chat, and the answer. */
const GARDEN: readonly (readonly [ask: string, say: string])[] = [
  [
    'Help me plan a small vegetable garden. I have two beds of 2 by 1 metres.',
    'Good size to start with. What do you like to eat, and how much sun do the beds get?',
  ],
  [
    'Tomatoes, beans, salad. Sun until about three.',
    'Then put the **tomatoes and beans** in the bed that gets the sun longest, and the salad in the other: it copes with shade.',
  ],
  [
    'When do I sow?',
    '| What | Sow indoors | Plant out |\n|---|---|---|\n| Tomatoes | March | After the last frost |\n| Beans | – | May |\n| Salad | – | April, then every three weeks |',
  ],
  ['How far apart do the tomatoes go?', 'About 50 cm. Four plants fill one side of the bed.'],
  [
    'Do the beans need support?',
    'Climbing beans do: two-metre canes, tied at the top. Dwarf beans don’t.',
  ],
  [
    'What goes in after the salad?',
    'In August, sow spinach or winter salad in the same rows. Both stand some frost.',
  ],
  [
    'Write me a shopping list.',
    '- Tomato seed, 1 packet\n- Climbing beans, 1 packet\n- Mixed salad, 2 packets\n- Canes, 2 m, 8 of them\n- Compost, 120 litres',
  ],
];

/** Long enough to open at its end, with earlier messages to read. */
function garden(now: number): PreviewChat {
  const story = new Story('2', now).ago(3 * DAY).open('ask', 60);
  GARDEN.forEach(([ask, say], i) =>
    story.ago(3 * DAY - (i + 1) * 20 * MINUTE).ask(ask).say(say).end(),
  );
  return { id: '2', name: 'Plan the vegetable garden', steps: story.spent(14).steps };
}

const library = (now: number): PreviewChat => ({
  id: '3',
  name: 'Update the photo library',
  steps: new Story('3', now)
    .ago(4 * MINUTE)
    .open('auto', 150)
    .ask('Update the photo library to its new version and fix what breaks.')
    .say('I’ve read the release notes. Two calls were renamed, and both are used here.')
    .tool(
      'Grep',
      { pattern: 'resizeTo|fromBuffer', path: 'src' },
      'src/thumbs.ts:22\nsrc/thumbs.ts:41\nsrc/export.ts:9',
    )
    .running('Bash', {
      command: 'npm install && npm test',
      description: 'Install the new version and run every test',
    })
    .spent(8).steps,
});

const naming = (now: number): PreviewChat => ({
  id: '4',
  name: 'Name the new sync option',
  steps: new Story('4', now)
    .ago(6 * DAY)
    .open('ask', 20)
    .ask('What should we call the option that syncs only on Wi-Fi?')
    .say('“Sync on Wi-Fi only”. It says what happens, and it reads well next to a switch.')
    .end()
    .spent(2)
    .add('session.stopping', { cause: 'close' })
    .add('session.closed').steps,
});

const tidy = (now: number): PreviewChat => ({
  id: '5',
  name: 'Nightly tidy',
  run: { service: 'maintenance' },
  steps: new Story('5', now)
    .ago(7 * HOUR)
    .open('auto', 40)
    .ask('Find branches that were merged more than a month ago, and list them.', 'service:maintenance')
    .tool(
      'Bash',
      { command: 'git branch --merged main' },
      'feat/thumbnails\nfix/export-dates\nfix/wifi-sync',
    )
    .say(
      'Three merged branches are older than a month: `feat/thumbnails`, `fix/export-dates` and `fix/wifi-sync`.',
    )
    .end()
    .spent(4).steps,
});

const backup = (now: number): PreviewChat => ({
  id: '6',
  name: 'Weekly backup check',
  run: { service: 'maintenance' },
  steps: new Story('6', now)
    .ago(40 * MINUTE)
    .open('agent', 40)
    .ask('Check that last night’s backup can be restored.', 'service:maintenance')
    .waits('Bash', { command: 'restore --from backups/latest --to scratch/restore-check' })
    .spent(3).steps,
  approved: {
    result: 'Restored 48,112 files. Checksums match.',
    reply: 'Last night’s backup restores completely: 48,112 files, and every checksum matches.',
  },
});

const AGENDA = ['calendar', '+agenda', '--today'];

/** Uses Google, which asks in every mode until it is allowed in the chat. */
const seeds = (now: number): PreviewChat => ({
  id: '12',
  name: 'Find an hour for the seed order',
  steps: new Story('12', now)
    .ago(2 * MINUTE)
    .open('auto', 100)
    .ask('Find a free hour in my calendar today, and put the seed order there.')
    .say('I’ll look at today’s calendar first.')
    .waits('gws_run', { args: AGENDA })
    .spent(2).steps,
  approved: {
    result: '09:30  Team call\n12:00  Lunch with Sam\n15:00  Dentist',
    reply: 'You’re free from 10:30 to 12:00. I’ll put the seed order at 10:30.',
    next: {
      tool: 'gws_run',
      args: {
        args: [
          'calendar',
          '+insert',
          '--summary',
          'Seed order',
          '--start',
          '10:30',
          '--end',
          '11:30',
        ],
      },
      result: 'Created: Seed order, 10:30 to 11:30',
      reply: 'Done: **Seed order** is in today’s calendar, from 10:30 to 11:30.',
    },
  },
  answers: {
    tool: 'gws_run',
    args: { args: AGENDA },
    result: '09:30  Team call\n10:30  Seed order\n12:00  Lunch with Sam\n15:00  Dentist',
    reply: 'I looked at your calendar again: **Seed order** is there, between the team call and lunch.',
  },
});

/** The chats and runs of an ordinary day. */
export const everydayChats = (now: number): PreviewChat[] =>
  [importer, garden, library, naming, tidy, backup, seeds].map((chat) => chat(now));

/** One chat for each way a chat can need the owner, beyond a waiting approval. */
export const troubledChats = (now: number): PreviewChat[] => [
  {
    id: '7',
    name: 'Move the photos to the new disk',
    steps: new Story('7', now)
      .ago(90 * MINUTE)
      .open('auto')
      .ask('Move the 2024 folder to the new disk.')
      .tried('Bash', { command: 'mv photos/2024 archive/2024' }, 'op.outcome_unknown', {
        reason: 'harness_lost',
      })
      .end('failed')
      .spent(5).steps,
  },
  {
    id: '8',
    name: 'Translate the help pages',
    steps: new Story('8', now)
      .ago(2 * HOUR)
      .open('agent', 10)
      .ask('Translate the help pages to Greek.')
      .say('Six of the fourteen pages are done.')
      .end('limit')
      .spent(10).steps,
  },
  {
    id: '9',
    name: 'Fix the calendar export',
    steps: new Story('9', now)
      .ago(3 * HOUR)
      .open('agent')
      .ask('The calendar export is an hour off in summer. Fix it.')
      .say('The export writes local times with no time zone.')
      .end('failed')
      .spent(6)
      .add('session.stopping', { cause: 'harness_lost' })
      .add('session.unavailable', { reason: 'not_quiesced' }).steps,
  },
  {
    id: '10',
    name: 'Write the release notes',
    steps: new Story('10', now)
      .ago(5 * HOUR)
      .open('agent')
      .ask('Write the release notes for 2.4.')
      .end('failed')
      .spent(1).steps,
  },
  {
    id: '11',
    name: 'Clean up old thumbnails',
    steps: new Story('11', now)
      .ago(14 * HOUR)
      .open('agent')
      .ask('Delete thumbnails whose photo is gone.')
      .tried('Bash', { command: 'rm -r cache/thumbs/orphans' }, 'op.denied', { reason: 'expired' })
      .say('The request expired, so nothing was deleted. I listed the 310 files in `orphans.txt` instead.')
      .end()
      .spent(7).steps,
  },
];
