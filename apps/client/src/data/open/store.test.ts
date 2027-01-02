import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { useSession } from '../store';
import {
  capabilitiesOf,
  createOpenStore,
  HARNESS_CACHE_MAX,
  harnessKey,
  lacks,
  NO_INSTRUCTIONS,
  WORKING_COPY_INSTRUCTIONS,
  type OpenChoice,
} from './store';
import { ACCOUNTS, CLAUDE, CODEX, json, opened } from './test-fixtures';

interface Call {
  url: string;
  body?: Record<string, unknown>;
}

let calls: Call[];
let answers: Record<string, (body: Record<string, unknown> | undefined, n: number) => Response>;
let copies: number;

function fetchImpl(url: string, init?: RequestInit): Promise<Response> {
  const body = init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : undefined;
  calls.push({ url, body });
  const n = calls.filter((c) => c.url === url).length;
  const answer = answers[url];
  return Promise.resolve(answer ? answer(body, n) : json(404, {}));
}

function store() {
  let id = 0;
  return createOpenStore({
    fetchImpl: fetchImpl as typeof fetch,
    newId: () => `id-${++id}`,
    storage: null,
  });
}

const CHOICE: OpenChoice = {
  harness: 'claude-code',
  account: 'work-key',
  model: 'model-large',
  mode: 'agent',
  budget: 50,
};

/** `GET /api/me` with no services process configured, or from an older gateway. */
const ME = {
  device: 'iPhone',
  expires_at: 1_900_000_000_000,
  kernel: { state: 'connected', owner: 'o1', generation: 3 },
};

const commands = () => calls.filter((c) => c.url === '/api/command').map((c) => c.body);

beforeEach(() => {
  calls = [];
  copies = 0;
  answers = {
    '/api/manifests': () => json(200, { result: { cursor: 'start', manifests: [CLAUDE, CODEX] } }),
    '/api/accounts': () => json(200, { result: { cursor: 'start', accounts: ACCOUNTS } }),
    '/api/repositories': () => json(200, { repositories: [{ name: 'project' }] }),
    // Each request identifier gets its own copy; the same one again, the same copy.
    '/api/working-copies': (b) => {
      copies += 1;
      return json(200, { repository: b?.repository, path: `/copies/project--${String(b?.request)}` });
    },
    '/api/me': () => json(200, ME),
    '/api/command': () => opened('7'),
  };
  useSession.setState({ kernel: { state: 'connected', owner: 'o1', generation: 3 } });
});

afterEach(() => {
  useSession.setState({ kernel: null });
  vi.restoreAllMocks();
});

describe('opening a chat', () => {
  it('reads the manifests, the accounts and the repositories', async () => {
    const s = store();
    await s.getState().load();
    expect(s.getState().manifests).toEqual({ state: 'loaded', value: [CLAUDE, CODEX] });
    expect(s.getState().accounts).toEqual({ state: 'loaded', value: ACCOUNTS });
    expect(s.getState().repositories).toEqual({ state: 'loaded', value: ['project'] });
  });

  it('names a source that could not be read, with the kernel’s read refusal', async () => {
    answers['/api/accounts'] = () => json(503, { refused: { code: 'read_failed' } });
    const s = store();
    await s.getState().load();
    expect(s.getState().accounts).toEqual({
      state: 'failed',
      refusal: { source: 'read', code: 'read_failed' },
    });
    expect(s.getState().manifests.state).toBe('loaded');
  });

  it('names the open with a bare UUID, by which the gateway knows a chat opened here', async () => {
    // `opened_in_app` in apps/gateway/src/chats.rs: any other form, and an
    // empty chat a service writes in first would be listed as its run.
    const s = createOpenStore({ fetchImpl: fetchImpl as typeof fetch, storage: null });
    await s.getState().open(CHOICE);
    expect(commands()[0]?.id).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/);
  });

  it('opens with the choices as made, and no working copy without a repository', async () => {
    const s = store();
    expect(await s.getState().open(CHOICE)).toBe('7');
    expect(calls.map((c) => c.url)).toEqual(['/api/me', '/api/command']);
    // Whole: without a services process the open has no `serves`, not an empty one.
    expect(commands()[0]).toEqual({
      id: 'id-2',
      owner: 'o1',
      generation: 3,
      command: {
        method: 'session.open',
        config: {
          harness: 'claude-code',
          account: 'work-key',
          model: 'model-large',
          instructions: NO_INSTRUCTIONS,
          mode: 'agent',
          budget: 50,
        },
      },
    });
    expect(s.getState().attempt).toMatchObject({ state: 'opened', session: '7' });
    expect(s.getState().harnessOf).toEqual({ [harnessKey('o1', '7')]: 'claude-code' });
  });

  it('gives two chats on one repository two working copies, each named in its open', async () => {
    const s = store();
    answers['/api/command'] = (_b, n) => opened(String(10 + n));
    expect(await s.getState().open({ ...CHOICE, repository: 'project' })).toBe('11');
    expect(await s.getState().open({ ...CHOICE, repository: 'project' })).toBe('12');
    const copyCalls = calls.filter((c) => c.url === '/api/working-copies');
    expect(copyCalls).toHaveLength(2);
    expect(copyCalls[0].body?.request).not.toEqual(copyCalls[1].body?.request);
    const configs = calls
      .filter((c) => c.url === '/api/command')
      .map(
        (c) =>
          (c.body?.command as { config: { write_roots: string[]; instructions: string } }).config,
      );
    expect(configs.map((c) => c.write_roots)).toEqual([
      [`/copies/project--id-1`],
      [`/copies/project--id-3`],
    ]);
    // Each is told to read its repository's instructions (mvp.md line 3.3c).
    expect(configs.map((c) => c.instructions)).toEqual([
      WORKING_COPY_INSTRUCTIONS.digest,
      WORKING_COPY_INSTRUCTIONS.digest,
    ]);
    expect(configs[0].write_roots).not.toEqual(configs[1].write_roots);
  });

  it('shows the kernel’s refusal of the open, and keeps nothing as opened', async () => {
    answers['/api/command'] = () =>
      json(409, { refused: { code: 'account_expired', detail: 'expired at 12:00' } });
    const s = store();
    expect(await s.getState().open(CHOICE)).toBeNull();
    expect(s.getState().attempt).toMatchObject({
      state: 'refused',
      stage: 'open',
      refusal: { source: 'command', code: 'account_expired', detail: 'expired at 12:00' },
    });
    expect(s.getState().harnessOf).toEqual({});
  });

  it('shows a working copy the gateway could not make, and sends no open', async () => {
    answers['/api/working-copies'] = () => json(503, { gateway: { code: 'working_copy_failed' } });
    const s = store();
    expect(await s.getState().open({ ...CHOICE, repository: 'project' })).toBeNull();
    expect(s.getState().attempt).toMatchObject({
      state: 'refused',
      stage: 'working_copy',
      refusal: { source: 'gateway', code: 'working_copy_failed' },
    });
    expect(calls.some((c) => c.url === '/api/command')).toBe(false);
  });

  it('after a lost answer, sends the same copy request and the same command again', async () => {
    answers['/api/command'] = (_b, n) =>
      n === 1 ? json(503, { gateway: { code: 'outcome_unknown' } }) : opened('7');
    const s = store();
    expect(await s.getState().open({ ...CHOICE, repository: 'project' })).toBeNull();
    expect(s.getState().attempt?.state).toBe('uncertain');
    expect(await s.getState().retry()).toBe('7');
    const commands = calls.filter((c) => c.url === '/api/command');
    expect(commands).toHaveLength(2);
    expect(commands[1].body).toEqual(commands[0].body);
    // The copy was made once and not asked for again.
    expect(copies).toBe(1);
  });

  it('uses the copy of a refused open again for the next open on that repository', async () => {
    answers['/api/command'] = (_b, n) =>
      n === 1 ? json(409, { refused: { code: 'budget' } }) : opened('8');
    const s = store();
    await s.getState().open({ ...CHOICE, repository: 'project' });
    expect(await s.getState().open({ ...CHOICE, repository: 'project', budget: 10 })).toBe('8');
    expect(copies).toBe(1);
    const [first, second] = calls.filter((c) => c.url === '/api/command');
    // A new command, with the same working copy.
    expect(second.body?.id).not.toEqual(first.body?.id);
    expect((second.body?.command as { config: unknown }).config).toMatchObject({
      budget: 10,
      write_roots: ['/copies/project--id-1'],
    });
  });

  it('lets the services process deliver into the chat, where the gateway names one', async () => {
    answers['/api/me'] = () => json(200, { ...ME, services: 'mitzo' });
    const s = store();
    expect(await s.getState().open(CHOICE)).toBe('7');
    expect(commands()[0]).toMatchObject({
      command: {
        method: 'session.open',
        serves: [{ name: 'mitzo', deliver: true, restart: false }],
      },
    });
  });

  it('asks for the name at each open, and a retry sends the command as it was made', async () => {
    // Set up while this device had Mitzo open, and taken out again.
    answers['/api/me'] = (_b, n) => json(200, n === 2 ? { ...ME, services: 'mitzo' } : ME);
    answers['/api/command'] = (_b, n) =>
      n === 2 ? json(503, { gateway: { code: 'outcome_unknown' } }) : opened(String(n));
    const s = store();
    await s.getState().open(CHOICE);
    await s.getState().open(CHOICE);
    expect(s.getState().attempt?.state).toBe('uncertain');
    expect(await s.getState().retry()).toBe('3');
    const [first, second, again] = commands();
    expect(first?.command).not.toHaveProperty('serves');
    expect(second?.command).toHaveProperty('serves');
    expect(again).toEqual(second);
  });

  it.each([
    ['does not answer', () => Promise.reject(new TypeError('offline')), 'network', 'unreachable'],
    ['gives no name that can be read', () => json(200, { ...ME, services: 1 }), 'network', 'unexpected_answer'],
    ['cannot tell who asks', () => json(503, { gateway: { code: 'store_unavailable' } }), 'gateway', 'store_unavailable'],
  ] as const)(
    'opens nothing if the gateway %s: the chat would stay without the grant',
    async (_what, answer, source, code) => {
      answers['/api/me'] = answer as () => Response;
      const s = store();
      expect(await s.getState().open({ ...CHOICE, repository: 'project' })).toBeNull();
      // Refused, not uncertain: no command was made, so the next Send is a new try.
      expect(s.getState().attempt).toMatchObject({
        state: 'refused',
        stage: 'open',
        refusal: { source, code },
      });
      expect(commands()).toEqual([]);
      answers['/api/me'] = () => json(200, ME);
      expect(await s.getState().open({ ...CHOICE, repository: 'project' })).toBe('7');
      expect(copies).toBe(1);
    },
  );

  it('refuses to open while the kernel is unreachable, and sends nothing', async () => {
    useSession.setState({ kernel: { state: 'unreachable', code: 'kernel_unreachable' } });
    const s = store();
    expect(await s.getState().open(CHOICE)).toBeNull();
    expect(s.getState().attempt).toMatchObject({
      state: 'refused',
      refusal: { source: 'gateway', code: 'kernel_unreachable' },
    });
    expect(calls).toEqual([]);
  });
});

describe('what a chat’s harness can do', () => {
  it('is its manifest’s, for a chat opened here', async () => {
    answers['/api/command'] = () => opened('5');
    const s = store();
    await s.getState().load();
    await s.getState().open({ ...CHOICE, harness: 'codex', account: 'openai', model: 'model-o' });
    expect(capabilitiesOf(s.getState(), 'o1', '5')).toEqual(CODEX.capabilities);
    expect(lacks(s.getState(), 'o1', '5', 'steering')).toBe(true);
  });

  it('is unknown for a chat opened elsewhere when several harnesses are admitted', async () => {
    const s = store();
    await s.getState().load();
    expect(capabilitiesOf(s.getState(), 'o1', '99')).toBeUndefined();
    // Unknown is not lacking: the kernel decides, and its refusal is shown.
    expect(lacks(s.getState(), 'o1', '99', 'steering')).toBe(false);
  });

  it('is the one manifest’s when only one is admitted', async () => {
    answers['/api/manifests'] = () => json(200, { result: { cursor: 'start', manifests: [CODEX] } });
    const s = store();
    await s.getState().load();
    expect(lacks(s.getState(), 'o1', '99', 'steering')).toBe(true);
    expect(lacks(s.getState(), 'o1', '99', 'interrupt_stops_tools')).toBe(true);
  });

  it('is never another installation’s: the cache is keyed by the kernel’s owner', async () => {
    answers['/api/command'] = () => opened('5');
    const s = store();
    await s.getState().load();
    await s.getState().open({ ...CHOICE, harness: 'codex', account: 'openai', model: 'model-o' });
    expect(s.getState().harnessOf).toEqual({ [harnessKey('o1', '5')]: 'codex' });
    // A reinstalled kernel, with a new owner, numbers its sessions from 1 again.
    expect(capabilitiesOf(s.getState(), 'o2', '5')).toBeUndefined();
    expect(lacks(s.getState(), 'o2', '5', 'steering')).toBe(false);
    expect(lacks(s.getState(), undefined, '5', 'steering')).toBe(false);
  });

  it('keeps at most a bounded number of chats, dropping the oldest', async () => {
    const kept = new Map<string, string>();
    const seeded = Object.fromEntries(
      Array.from({ length: HARNESS_CACHE_MAX }, (_, i) => [harnessKey('o1', String(1000 + i)), 'claude-code']),
    );
    kept.set('mitzo.harnessOf', JSON.stringify(seeded));
    const storage = { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => void kept.set(k, v) };
    answers['/api/command'] = () => opened('5');
    const s = createOpenStore({ fetchImpl: fetchImpl as typeof fetch, storage });
    await s.getState().open(CHOICE);
    const now = s.getState().harnessOf;
    expect(Object.keys(now)).toHaveLength(HARNESS_CACHE_MAX);
    expect(now[harnessKey('o1', '1000')]).toBeUndefined();
    expect(now[harnessKey('o1', '5')]).toBe('claude-code');
  });

  it('keeps the harness of a chat opened here across a reload', async () => {
    const kept = new Map<string, string>();
    const storage = { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => void kept.set(k, v) };
    answers['/api/command'] = () => opened('5');
    const first = createOpenStore({ fetchImpl: fetchImpl as typeof fetch, storage });
    await first.getState().open(CHOICE);
    const second = createOpenStore({ fetchImpl: fetchImpl as typeof fetch, storage });
    expect(second.getState().harnessOf).toEqual({ [harnessKey('o1', '5')]: 'claude-code' });
  });
});

describe('an attempt’s lifetime', () => {
  it('is not replaced while its answer is lost: a new open sends nothing', async () => {
    answers['/api/command'] = () => json(503, { gateway: { code: 'outcome_unknown' } });
    const s = store();
    await s.getState().open({ ...CHOICE, repository: 'project' });
    const before = s.getState().attempt;
    expect(before?.state).toBe('uncertain');
    const sent = calls.length;
    expect(await s.getState().open({ ...CHOICE, repository: 'project' })).toBeNull();
    expect(calls).toHaveLength(sent);
    expect(s.getState().attempt).toEqual(before);
  });

  it('a fresh sheet forgets one that opened or was refused, and keeps one that is uncertain', async () => {
    const s = store();
    await s.getState().open(CHOICE);
    expect(s.getState().attempt?.state).toBe('opened');
    s.getState().fresh();
    expect(s.getState().attempt).toBeNull();

    answers['/api/command'] = () => json(409, { refused: { code: 'budget' } });
    await s.getState().open(CHOICE);
    s.getState().fresh();
    expect(s.getState().attempt).toBeNull();

    answers['/api/command'] = () => json(503, { gateway: { code: 'outcome_unknown' } });
    await s.getState().open(CHOICE);
    s.getState().fresh();
    expect(s.getState().attempt?.state).toBe('uncertain');
  });
});

describe('the working-copy instructions', () => {
  // Tests run from apps/client (the vitest root); the repository is two up.
  const daemon = readFileSync(
    resolve(process.cwd(), '../../crates/kerneld/src/working-copy-instructions.txt'),
    'utf8',
  ).trimEnd();
  const sha256 = (text: string) => `sha256:${createHash('sha256').update(text).digest('hex')}`;

  it("are the daemon's text, under the digest the daemon knows it by", () => {
    expect(WORKING_COPY_INSTRUCTIONS.text).toBe(daemon);
    expect(WORKING_COPY_INSTRUCTIONS.digest).toBe(sha256(daemon));
    expect(NO_INSTRUCTIONS).toBe(sha256(''));
  });
});
