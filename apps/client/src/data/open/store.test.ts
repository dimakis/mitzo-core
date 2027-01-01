import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { useSession } from '../store';
import {
  capabilitiesOf,
  createOpenStore,
  HARNESS_CACHE_MAX,
  harnessKey,
  lacks,
  type OpenChoice,
} from './store';
import { FakeSource, opening, prompt, script, TURN_1, type Wire } from '../chat/test-fixtures';
import {
  ACCOUNTS,
  CLAUDE,
  CODEX,
  EARLIER_DIGEST,
  EARLIER_REVISION,
  json,
  NOTHING_DIGEST,
  opened,
  REVISION,
  told,
  type Ask,
} from './test-fixtures';

interface Call {
  url: string;
  body?: Record<string, unknown>;
}

let calls: Call[];
let answers: Record<string, (body: Record<string, unknown> | undefined, n: number) => Response | Promise<Response>>;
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
    factory: (url) => new FakeSource(url),
    storage: null,
  });
}

const CHOICE: OpenChoice = {
  harness: 'claude-code',
  account: 'work-key',
  model: 'model-large',
  mode: 'agent',
  budget: 50,
  knowledge: 'latest',
};

const commands = () => calls.filter((c) => c.url === '/api/command');
const without = (why: string) => json(409, { gateway: { code: 'knowledge_unavailable', why } });

beforeEach(() => {
  calls = [];
  copies = 0;
  answers = {
    '/api/manifests': () => json(200, { result: { cursor: 'start', manifests: [CLAUDE, CODEX] } }),
    '/api/accounts': () => json(200, { result: { cursor: 'start', accounts: ACCOUNTS } }),
    '/api/knowledge': () => json(200, { revision: REVISION }),
    '/api/instructions': async (b) => json(200, await told(b as unknown as Ask)),
    '/api/repositories': () => json(200, { repositories: [{ name: 'project' }] }),
    // Each request identifier gets its own copy; the same one again, the same copy.
    '/api/working-copies': (b) => {
      copies += 1;
      return json(200, { repository: b?.repository, path: `/copies/project--${String(b?.request)}` });
    },
    '/api/command': () => opened('7'),
  };
  useSession.setState({ kernel: { state: 'connected', owner: 'o1', generation: 3 } });
});

afterEach(() => {
  useSession.setState({ kernel: null });
  vi.restoreAllMocks();
});

describe('opening a chat', () => {
  it('reads the manifests, the accounts, the repositories and the knowledge', async () => {
    const s = store();
    await s.getState().load();
    expect(s.getState().manifests).toEqual({ state: 'loaded', value: [CLAUDE, CODEX] });
    expect(s.getState().accounts).toEqual({ state: 'loaded', value: ACCOUNTS });
    expect(s.getState().repositories).toEqual({ state: 'loaded', value: ['project'] });
    expect(s.getState().knowledge).toEqual({ state: 'loaded', value: REVISION });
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
    expect(commands()[0].body?.id).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/);
  });

  it('opens with the choices as made, and no working copy without a repository', async () => {
    const s = store();
    expect(await s.getState().open(CHOICE)).toBe('7');
    expect(calls.map((c) => c.url)).toEqual(['/api/instructions', '/api/command']);
    const ask = { working_copy: false, knowledge: 'latest' };
    expect(calls[0].body).toEqual(ask);
    expect(calls[1].body).toEqual({
      id: 'id-2',
      owner: 'o1',
      generation: 3,
      command: {
        method: 'session.open',
        config: {
          harness: 'claude-code',
          account: 'work-key',
          model: 'model-large',
          instructions: (await told(ask)).digest,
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
    const { digest } = await told({ working_copy: true, knowledge: 'latest' });
    expect(configs.map((c) => c.instructions)).toEqual([digest, digest]);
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
    expect(calls.filter((c) => c.url === '/api/instructions')).toHaveLength(1);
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

describe('what a chat is told', () => {
  let warned: unknown[][];
  beforeEach(() => {
    warned = [];
    vi.spyOn(console, 'warn').mockImplementation((...a) => void warned.push(a));
    FakeSource.opened = [];
  });
  afterEach(() => void vi.restoreAllMocks());

  /** What the attempt came to, when nothing after the text was asked for. */
  async function notOpened(choice: Partial<OpenChoice> = {}) {
    const s = store();
    expect(await s.getState().open({ ...CHOICE, repository: 'project', ...choice })).toBeNull();
    expect(calls.map((c) => c.url)).toEqual(['/api/instructions']);
    expect(s.getState().attempt).toMatchObject({ state: 'refused', stage: 'instructions' });
    return s;
  }

  it('opens nothing with a text that does not have its digest, and records both digests', async () => {
    const made = await told({ working_copy: true, knowledge: 'latest' });
    answers['/api/instructions'] = () => json(200, { ...made, text: `${made.text}.` });
    const s = await notOpened();
    expect(s.getState().attempt?.refusal).toEqual({ source: 'device', code: 'digest_mismatch' });
    const found = expect.stringMatching(/^sha256:[0-9a-f]{64}$/);
    expect(warned[0][1]).toEqual({
      stage: 'instructions',
      code: 'digest_mismatch',
      digest: made.digest,
      found,
    });
    expect((warned[0][1] as { found: string }).found).not.toBe(made.digest);
  });

  it('opens nothing when this device cannot hash the text', async () => {
    vi.spyOn(crypto.subtle, 'digest').mockRejectedValue(new Error('not here'));
    answers['/api/instructions'] = () => json(200, { digest: NOTHING_DIGEST, text: '', parts: [] });
    const s = await notOpened({ knowledge: 'none' });
    expect(s.getState().attempt?.refusal).toEqual({ source: 'device', code: 'digest_unchecked' });
  });

  it('with no knowledge opens nothing, says why, and opens once the owner goes without', async () => {
    answers['/api/instructions'] = async (b) =>
      b?.knowledge === 'latest'
        ? without('publication_broken')
        : json(200, await told(b as unknown as Ask));
    const s = await notOpened();
    const refusal = { source: 'gateway', code: 'knowledge_unavailable', why: 'publication_broken' };
    expect(s.getState().attempt?.refusal).toEqual(refusal);
    expect(s.getState().knowledge).toEqual({ state: 'failed', refusal });
    expect(await s.getState().open({ ...CHOICE, knowledge: 'none' })).toBe('7');
    expect(commands()[0].body).toMatchObject({
      command: { config: { instructions: NOTHING_DIGEST } },
    });
  });

  it.each([
    ['latest', 'none'],
    ['none', 'latest'],
  ] as const)('opens nothing when it asked for %s and was given %s', async (asked, given) => {
    answers['/api/instructions'] = async () =>
      json(200, await told({ working_copy: true, knowledge: given }));
    const s = await notOpened({ knowledge: asked });
    expect(s.getState().attempt?.refusal).toEqual({ source: 'network', code: 'unexpected_answer' });
  });

  it('a lost answer about the text leaves no doubt: nothing was opened', async () => {
    answers['/api/instructions'] = () => json(503, { gateway: { code: 'outcome_unknown' } });
    await notOpened();
  });

  it('a newer publication than the one shown is the one it starts with, and is shown', async () => {
    const s = store();
    await s.getState().load();
    const newer = 'f00d1234'.repeat(5);
    answers['/api/instructions'] = async (b) => json(200, await told(b as unknown as Ask, newer));
    expect(await s.getState().open(CHOICE)).toBe('7');
    expect(s.getState().attempt?.told?.revision).toBe(newer);
    expect(s.getState().knowledge).toEqual({ state: 'loaded', value: newer });
  });

  describe('of an open chat', () => {
    const PATH = `/api/instructions/${encodeURIComponent(EARLIER_DIGEST)}`;
    beforeEach(() => {
      const ask = { working_copy: true, knowledge: 'latest' };
      answers[PATH] = async () => json(200, await told(ask, EARLIER_REVISION));
    });
    const read = async (digest: string | null | undefined, ...log: Wire[]) => {
      const s = store();
      const done = s.getState().readTold('1', digest);
      FakeSource.opened[0]?.send(...log);
      await done;
      return s.getState().toldOf['1'];
    };
    const TOLD = { state: 'loaded', value: { digest: EARLIER_DIGEST, revision: EARLIER_REVISION } };

    it('is read by the digest of its opening', async () => {
      expect(await read(EARLIER_DIGEST)).toEqual(TOLD);
      expect(FakeSource.opened).toHaveLength(0);
    });

    it('is not recorded for a chat whose opening has no digest', async () => {
      expect(await read(null)).toEqual({ state: 'loaded', value: null });
      expect(calls).toEqual([]);
    });

    it('is found from the start of the log for a long chat', async () => {
      const { ev } = script();
      expect(await read(undefined, ev('session.opening', opening('agent', EARLIER_DIGEST)))).toEqual(TOLD);
      expect(FakeSource.opened.map((o) => [o.url, o.readyState])).toEqual([
        ['/api/events?after=start&session=1', 2],
      ]);
      FakeSource.opened = [];
      expect(await read(undefined, script().ev('session.opening', opening()))).toEqual({
        state: 'loaded',
        value: null,
      });
    });

    it('says so when the log no longer has its opening', async () => {
      expect(await read(undefined, script().ev('turn.started', prompt(TURN_1, 'Hello')))).toEqual({
        state: 'failed',
        refusal: { source: 'device', code: 'opening_not_kept' },
      });
    });

    it('names a part of a kind this client does not know', async () => {
      const made = await told({ working_copy: true, knowledge: 'latest' }, EARLIER_REVISION);
      const parts = [...made.parts, { kind: 'profile', id: 'p', revision: 2 }];
      answers[PATH] = () => json(200, { ...made, parts });
      expect(await read(EARLIER_DIGEST)).toMatchObject({ value: { others: ['profile'] } });
    });

    it('is not shown from a text that does not have its digest, or has another', async () => {
      const made = await told({ working_copy: true, knowledge: 'latest' }, EARLIER_REVISION);
      answers[PATH] = () => json(200, { ...made, text: 'Another.' });
      expect(await read(EARLIER_DIGEST)).toMatchObject({ refusal: { code: 'digest_mismatch' } });
      answers[PATH] = async () => json(200, await told({ working_copy: true, knowledge: 'latest' }));
      expect(await read(EARLIER_DIGEST)).toMatchObject({ refusal: { code: 'unexpected_answer' } });
    });

    it('can be asked for again after a failure, and is read once', async () => {
      const s = store();
      const answer = answers[PATH];
      answers[PATH] = () => json(503, { gateway: { code: 'store_unavailable' } });
      await s.getState().readTold('1', EARLIER_DIGEST);
      expect(s.getState().toldOf['1']).toMatchObject({ state: 'failed' });
      expect(warned).toHaveLength(1);
      answers[PATH] = answer;
      for (let i = 0; i < 2; i += 1) await s.getState().readTold('1', EARLIER_DIGEST);
      expect(s.getState().toldOf['1']).toEqual(TOLD);
      expect(calls).toHaveLength(2);
    });
  });
});
