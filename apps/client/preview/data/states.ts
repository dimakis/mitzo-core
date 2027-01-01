// The example states the bar above the preview offers. A state is all the
// gateway knows when the page opens: the chats, what needs the owner, the
// work, the accounts and the devices. Each is made afresh, so nothing done in
// one shows in another. To show a new screen or case, add its data here or in
// the file it belongs to; the types are the client's own.

import type { DayUsage } from '../../src/data/accounts/store';
import type { KeyTry } from '../../src/data/accounts/tries';
import type { Device, KernelStatus, NeedsYouItem } from '../../src/data/gateway';
import { recoveryHoldItem, refusedItem, storageItem } from '../../src/data/needs-you/test-fixtures';
import type { AccountView, ManifestView } from '../../src/data/open/picker';
import { ACCOUNTS, CLAUDE, CODEX, REVISION } from '../../src/data/open/test-fixtures';
import type { WorkStub } from '../../src/data/work/stub';
import { DAY, HOUR, MINUTE, turnId } from '../story';
import { everydayChats, troubledChats, type PreviewChat } from './chats';
import { everydayWork, noWork } from './work';

export interface World {
  /** The page it opens on. */
  path: string;
  signedIn: boolean;
  kernel: KernelStatus;
  chats: PreviewChat[];
  /** What needs the owner beyond what the chats themselves say: see `needsYou` in ../gateway.ts. */
  needs: NeedsYouItem[];
  day: DayUsage;
  manifests: ManifestView[];
  accounts: AccountView[];
  repositories: string[];
  /** The knowledge a new chat starts with, or the gateway's code for why there is none. */
  knowledge: { revision: string } | { why: string };
  /** What a new chat is told arrives changed. */
  toldChanged?: boolean;
  keyTries: KeyTry[];
  devices: Device[];
  work: WorkStub;
}

export interface PreviewState {
  id: string;
  /** What the bar calls it. */
  label: string;
  world(now: number): World;
}

const CONNECTED: KernelStatus = { state: 'connected', owner: 'preview', generation: 1 };

const devices = (now: number): Device[] => [
  { id: 1, device: 'iPhone', expiresAt: now + 24 * DAY, state: 'live', push: true, self: true },
  { id: 2, device: 'MacBook', expiresAt: now + 11 * DAY, state: 'live', push: false, self: false },
  { id: 3, device: 'Old iPad', expiresAt: now - 40 * DAY, state: 'expired', push: false, self: false },
];

const everyday = (now: number): World => ({
  path: '/',
  signedIn: true,
  kernel: CONNECTED,
  chats: everydayChats(now),
  needs: [],
  day: { count: 57, cap: 500 },
  manifests: [CLAUDE, CODEX],
  accounts: ACCOUNTS,
  repositories: ['garden-planner', 'photo-importer'],
  knowledge: { revision: REVISION },
  keyTries: [],
  devices: devices(now),
  work: everydayWork(),
});

/** What cannot be read off the chats, one of each kind. */
const everyKind = (now: number): NeedsYouItem[] => [
  { ...refusedItem('10', 'old-key'), since: now - 5 * HOUR },
  {
    id: 'daily_cap',
    kind: 'daily_cap',
    group: 'blocking',
    reason: 'daily_cap',
    since: now - 25 * MINUTE,
    cursor: 'start',
    detail: { cap: 500 },
    resolve: [
      { by: 'command', command: { method: 'budget.set_cap' }, needs: ['value'] },
      { by: 'outside', action: 'wait_for_next_day' },
    ],
  },
  {
    id: 'approval_expired:11:g1.1',
    kind: 'approval_expired',
    group: 'decision',
    reason: 'expired',
    since: now - 2 * HOUR,
    cursor: 'start',
    session: '11',
    mode: 'agent',
    detail: { op: 'g1.1', turn: turnId('11', 1), tool: 'Bash', class: 'effectful' },
    resolve: [
      { by: 'application', action: 'ask_again' },
      { by: 'application', action: 'not_needed' },
    ],
  },
  { ...recoveryHoldItem('7'), since: now - 88 * MINUTE },
  { ...storageItem(), since: now - 3 * DAY },
];

export const STATES: [PreviewState, ...PreviewState[]] = [
  { id: 'everyday', label: 'An ordinary day', world: everyday },
  {
    id: 'empty',
    label: 'Nothing yet',
    world: (now) => ({
      ...everyday(now),
      chats: [],
      day: { count: 0 },
      accounts: [],
      repositories: [],
      devices: devices(now).slice(0, 1),
      work: noWork(),
    }),
  },
  {
    id: 'inbox',
    label: 'Every kind of Inbox item',
    world: (now) => ({
      ...everyday(now),
      path: '/needs-you',
      chats: [...everydayChats(now), ...troubledChats(now)],
      needs: everyKind(now),
      day: { count: 500, cap: 500 },
    }),
  },
  {
    id: 'new-chat',
    label: 'New chat: with your knowledge',
    world: (now) => ({ ...everyday(now), path: '/new' }),
  },
  {
    id: 'no-knowledge',
    label: 'New chat: no knowledge',
    world: (now) => ({
      ...everyday(now),
      path: '/new',
      knowledge: { why: 'publication_broken' },
    }),
  },
  {
    id: 'told-changed',
    label: 'New chat: the text arrives changed',
    world: (now) => ({ ...everyday(now), path: '/new', toldChanged: true }),
  },
  {
    id: 'unreachable',
    label: 'The kernel can’t be reached',
    world: (now) => ({
      ...everyday(now),
      kernel: { state: 'unreachable', code: 'kernel_unreachable' },
    }),
  },
  {
    id: 'key-added',
    label: 'A key was added on another device',
    world: (now) => ({
      ...everyday(now),
      keyTries: [
        {
          id: 1,
          at: now - 12 * MINUTE,
          device: 'MacBook',
          self: false,
          label: 'openai',
          kind: 'openai-api-key',
          answer: 'added',
          unseen: true,
        },
      ],
    }),
  },
  { id: 'signed-out', label: 'Signed out', world: (now) => ({ ...everyday(now), signedIn: false }) },
];

/** The state called `id`; the first one for a name this preview does not have. */
export const stateById = (id: string | undefined): PreviewState =>
  STATES.find((s) => s.id === id) ?? STATES[0];
