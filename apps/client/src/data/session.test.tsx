import { describe, expect, it, vi } from 'vitest';
import type { Gateway, Result } from './gateway';
import { createSessionStore } from './store';
import { FakeOutbox } from './chat/test-fixtures';

function gateway(over: Partial<Gateway>): Gateway {
  const unreachable = async (): Promise<Result<never>> => ({
    ok: false,
    refusal: { source: 'network', code: 'unreachable' },
  });
  return {
    signIn: unreachable,
    signOut: unreachable,
    me: unreachable,
    command: unreachable,
    sessions: unreachable,
    session: unreachable,
    turns: unreachable,
    registerPush: unreachable,
    devices: unreachable,
    removeDevice: unreachable,
    renewLogin: unreachable,
    needsYou: unreachable,
    ...new FakeOutbox().gateway(),
    dismissNeedsYou: unreachable,
    ...over,
  };
}

const signedIn = { state: 'signed_in', device: 'iPhone', expiresAt: 1 } as const;

describe('sign-out and login checks', () => {
  it('a sign-out that did not happen keeps the device signed in and says why', async () => {
    const store = createSessionStore(
      gateway({
        signOut: async () => ({
          ok: false,
          refusal: { source: 'gateway', code: 'store_unavailable' },
        }),
      }),
    );
    store.setState({ auth: signedIn });
    expect(await store.getState().signOut()).toBe(false);
    expect(store.getState().auth).toEqual(signedIn);
    expect(store.getState().signOutRefusal).toEqual({
      source: 'gateway',
      code: 'store_unavailable',
    });
  });

  it('a login the gateway no longer has is signed out', async () => {
    const store = createSessionStore(
      gateway({
        signOut: async () => ({
          ok: false,
          refusal: { source: 'gateway', code: 'not_signed_in' },
        }),
      }),
    );
    store.setState({ auth: signedIn });
    expect(await store.getState().signOut()).toBe(true);
    expect(store.getState().auth.state).toBe('signed_out');
  });

  it('a failed check keeps a known login, and otherwise says the gateway is unavailable', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const store = createSessionStore(gateway({}));
    await store.getState().check();
    expect(store.getState().auth).toEqual({
      state: 'unavailable',
      reason: { source: 'network', code: 'unreachable' },
    });
    store.setState({ auth: signedIn });
    await store.getState().check();
    expect(store.getState().auth).toEqual(signedIn);
    warn.mockRestore();
  });
});
