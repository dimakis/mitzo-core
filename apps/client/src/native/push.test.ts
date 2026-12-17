import { describe, expect, it, vi } from 'vitest';
import type { Auth } from '../data/store';
import { startPush, type PushDeps, type PushPlugin } from './push';

const ORIGIN = 'https://mac.example-tailnet.ts.net:8643';
const TOKEN = 'ab'.repeat(32);

type Listener = (arg: never) => void;

function rig(opts: { native?: boolean; permission?: string; registerOk?: boolean } = {}) {
  const listeners = new Map<string, Listener>();
  const plugin: PushPlugin = {
    requestPermissions: vi.fn(async () => ({ receive: opts.permission ?? 'granted' })),
    register: vi.fn(async () => {}),
    addListener: vi.fn(async (event: string, fn: Listener) => {
      listeners.set(event, fn);
      return {};
    }) as unknown as PushPlugin['addListener'],
  };
  let auth: Auth = { state: 'signed_out' };
  const subscribers: Array<(s: { auth: Auth }) => void> = [];
  const registerPush = vi.fn(async (_token: string) =>
    opts.registerOk === false
      ? { ok: false as const, refusal: { source: 'gateway' as const, code: 'store_unavailable' } }
      : { ok: true as const, value: null },
  );
  const open = vi.fn();
  const deps: PushDeps = {
    native: opts.native ?? true,
    plugin,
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
  const fire = (event: string, arg: unknown) => (listeners.get(event) as (a: unknown) => void)(arg);
  return { deps, plugin, registerPush, open, setAuth, fire };
}

const flush = () => new Promise((r) => setTimeout(r, 0));

describe('push in the phone app', () => {
  it('does nothing on the web', async () => {
    const r = rig({ native: false });
    await startPush(r.deps);
    expect(r.plugin.requestPermissions).not.toHaveBeenCalled();
  });

  it('registers the token once per login, after the token and after sign-in', async () => {
    const r = rig();
    await startPush(r.deps);
    expect(r.plugin.register).toHaveBeenCalledOnce();
    r.fire('registration', { value: TOKEN });
    await flush();
    expect(r.registerPush).not.toHaveBeenCalled();
    r.setAuth({ state: 'signed_in', device: 'iPhone', expiresAt: 1 });
    await flush();
    expect(r.registerPush).toHaveBeenCalledWith(TOKEN);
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
    r.fire('registration', { value: TOKEN });
    await flush();
    r.setAuth({ state: 'signed_in', device: 'iPhone', expiresAt: 1 });
    await flush();
    expect(r.registerPush).toHaveBeenCalledTimes(2);
  });

  it('asks for nothing more when notifications are not allowed', async () => {
    const r = rig({ permission: 'denied' });
    await startPush(r.deps);
    expect(r.plugin.register).not.toHaveBeenCalled();
  });

  it('opens a tapped route on the gateway and refuses any other', async () => {
    const r = rig();
    await startPush(r.deps);
    r.fire('pushNotificationActionPerformed', {
      notification: { data: { path: '/needs-you?item=a%3A1' } },
    });
    r.fire('pushNotificationActionPerformed', { notification: { data: { path: '//evil.example' } } });
    r.fire('pushNotificationActionPerformed', { notification: {} });
    expect(r.open.mock.calls).toEqual([['/needs-you?item=a%3A1']]);
  });
});
