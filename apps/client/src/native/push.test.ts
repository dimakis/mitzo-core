import { describe, expect, it, vi } from 'vitest';
import { createGateway } from '../data/gateway';
import type { Auth } from '../data/store';
import type { AnswerDigests, NativePush, NotificationData } from './bridge';
import { startPush, type PushDeps } from './push';
import { webBridge } from './web';

const ORIGIN = 'https://mac.example-tailnet.ts.net:8643';
const TOKEN = 'ab'.repeat(32);
const DIGESTS: AnswerDigests = { reads: '01'.repeat(32), answers: '02'.repeat(32) };

function rig(opts: { permission?: 'granted' | 'denied'; registerOk?: boolean } = {}) {
  let onToken: (t: string) => void = () => {};
  let onOpen: (d: NotificationData) => void = () => {};
  const push: NativePush = {
    answerDigests: vi.fn(async () => DIGESTS),
    requestPermission: vi.fn(async () => opts.permission ?? 'granted'),
    register: vi.fn(async () => {}),
    onToken: async (fn) => {
      onToken = fn;
    },
    onRegistrationError: async () => {},
    onOpen: async (fn) => {
      onOpen = fn;
    },
  };
  let auth: Auth = { state: 'signed_out' };
  const subscribers: Array<(s: { auth: Auth }) => void> = [];
  const registerPush = vi.fn(async (_token: string, _digests: AnswerDigests | null) =>
    opts.registerOk === false
      ? { ok: false as const, refusal: { source: 'gateway' as const, code: 'store_unavailable' } }
      : { ok: true as const, value: null },
  );
  const open = vi.fn();
  const deps: PushDeps = {
    bridge: { push },
    gateway: { registerPush },
    session: {
      getState: () => ({ auth }),
      subscribe: (fn) => {
        subscribers.push(fn);
        return () => {};
      },
    },
    open,
    origin: ORIGIN,
  };
  const setAuth = (a: Auth) => {
    auth = a;
    for (const s of subscribers) s({ auth });
  };
  return {
    deps,
    push,
    registerPush,
    open,
    setAuth,
    token: (t: string) => onToken(t),
    tap: (d: NotificationData) => onOpen(d),
  };
}

const flush = () => new Promise((r) => setTimeout(r, 0));

describe('push through the native bridge', () => {
  it('does nothing on the web', async () => {
    const r = rig();
    await startPush({ ...r.deps, bridge: webBridge });
    expect(r.push.requestPermission).not.toHaveBeenCalled();
  });

  it('registers the token once per login, after the token and after sign-in', async () => {
    const r = rig();
    await startPush(r.deps);
    expect(r.push.register).toHaveBeenCalledOnce();
    r.token(TOKEN);
    await flush();
    expect(r.registerPush).not.toHaveBeenCalled();
    r.setAuth({ state: 'signed_in', device: 'iPhone', expiresAt: 1 });
    await flush();
    expect(r.registerPush).toHaveBeenCalledWith(TOKEN, DIGESTS);
    r.setAuth({ state: 'signed_in', device: 'iPhone', expiresAt: 1 });
    await flush();
    expect(r.registerPush).toHaveBeenCalledOnce();
    // A new login registers again.
    r.setAuth({ state: 'signed_in', device: 'iPhone', expiresAt: 2 });
    await flush();
    expect(r.registerPush).toHaveBeenCalledTimes(2);
  });

  it('tries again after a refusal, on the next change', async () => {
    const r = rig({ registerOk: false });
    await startPush(r.deps);
    r.setAuth({ state: 'signed_in', device: 'iPhone', expiresAt: 1 });
    r.token(TOKEN);
    await flush();
    r.setAuth({ state: 'signed_in', device: 'iPhone', expiresAt: 1 });
    await flush();
    expect(r.registerPush).toHaveBeenCalledTimes(2);
  });

  it('registers for notifications also where none can be answered', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const without: Array<NativePush['answerDigests']> = [
      // An older app, and one whose Keychain refuses.
      async () => null,
      () => Promise.reject(Object.assign(new Error('no'), { code: 'keychain' })),
    ];
    for (const answerDigests of without) {
      const r = rig();
      r.push.answerDigests = answerDigests;
      await startPush(r.deps);
      r.setAuth({ state: 'signed_in', device: 'iPhone', expiresAt: 1 });
      r.token(TOKEN);
      await flush();
      expect(r.registerPush.mock.calls).toEqual([[TOKEN, null]]);
    }
    expect(warn.mock.calls).toEqual([
      [expect.any(String), { stage: 'push_secrets', code: 'keychain' }],
    ]);
    warn.mockRestore();
  });

  it('gives the gateway both digests, or neither', async () => {
    const bodies: unknown[] = [];
    vi.stubGlobal('fetch', async (_url: string, init: RequestInit) => {
      bodies.push(JSON.parse(String(init.body)));
      return new Response('{}', { status: 200 });
    });
    const gateway = createGateway();
    await gateway.registerPush(TOKEN, DIGESTS);
    await gateway.registerPush(TOKEN, null);
    expect(bodies).toEqual([
      { token: TOKEN, reads_sha256: DIGESTS.reads, answers_sha256: DIGESTS.answers },
      { token: TOKEN },
    ]);
    vi.unstubAllGlobals();
  });

  it('asks for nothing more when notifications are not allowed', async () => {
    const r = rig({ permission: 'denied' });
    await startPush(r.deps);
    expect(r.push.register).not.toHaveBeenCalled();
  });

  it('opens a tapped route on the gateway and refuses any other', async () => {
    const r = rig();
    await startPush(r.deps);
    r.tap({ path: '/needs-you?item=a%3A1' });
    r.tap({ path: '//evil.example' });
    r.tap({});
    expect(r.open.mock.calls).toEqual([['/needs-you?item=a%3A1']]);
  });
});
