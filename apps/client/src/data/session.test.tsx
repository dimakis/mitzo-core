import { act, renderHook } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { EventSourceLike } from './events';
import type { Gateway, Result } from './gateway';
import { createSessionStore, useSession } from './store';
import { useKernelEvents } from './use-kernel-events';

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

class FakeSource implements EventSourceLike {
  static opened: FakeSource[] = [];
  readyState = 1;
  onerror: ((e: Event) => void) | null = null;
  url: string;
  listeners = new Map<string, (e: MessageEvent<string>) => void>();
  constructor(url: string) {
    this.url = url;
    FakeSource.opened.push(this);
  }
  addEventListener(type: string, l: (e: MessageEvent<string>) => void) {
    this.listeners.set(type, l);
  }
  close() {
    this.readyState = 2;
  }
  emit(type: string, data: string, lastEventId = '') {
    this.listeners.get(type)?.(new MessageEvent(type, { data, lastEventId }));
  }
  closeFromServer() {
    this.readyState = 2;
    this.onerror?.(new Event('error'));
  }
}

const factory = (url: string) => new FakeSource(url);

describe('the event stream hook', () => {
  afterEach(() => {
    FakeSource.opened = [];
    vi.useRealTimers();
    useSession.setState({ auth: { state: 'checking' }, kernel: null });
  });

  it("keeps the kernel's read refusal as the stream's state, not the kernel's status", () => {
    useSession.setState({ auth: signedIn, kernel: { state: 'connected', owner: 'o', generation: 1 } });
    const { result } = renderHook(() => useKernelEvents('c1.9.0', 50, factory));
    act(() => FakeSource.opened[0].emit('refused', JSON.stringify({ code: 'cursor_ahead' })));
    expect(result.current.stream).toEqual({
      state: 'refused',
      refusal: { source: 'read', code: 'cursor_ahead' },
    });
    expect(useSession.getState().kernel).toEqual({
      state: 'connected',
      owner: 'o',
      generation: 1,
    });
  });

  it('opens a closed stream again from the last cursor while the device is signed in', async () => {
    vi.useFakeTimers();
    useSession.setState({ auth: signedIn, check: async () => {} });
    const { result } = renderHook(() => useKernelEvents('head', 50, factory));
    act(() =>
      FakeSource.opened[0].emit(
        'kernel',
        JSON.stringify({ cursor: 'c1.4.0', type: 'session.open' }),
        'c1.4.0',
      ),
    );
    await act(async () => {
      FakeSource.opened[0].closeFromServer();
      await Promise.resolve();
    });
    expect(result.current.stream).toEqual({ state: 'reopening', inMs: 1000 });
    expect(FakeSource.opened).toHaveLength(1);
    await act(async () => {
      vi.advanceTimersByTime(1000);
    });
    expect(FakeSource.opened).toHaveLength(2);
    expect(FakeSource.opened[1].url).toBe('/api/events?after=c1.4.0');
    expect(result.current.stream).toEqual({ state: 'live' });
    expect(result.current.events.map((e) => e.cursor)).toEqual(['c1.4.0']);
  });

  it('does not reopen once the device is signed out', async () => {
    vi.useFakeTimers();
    useSession.setState({
      auth: signedIn,
      check: async () => useSession.setState({ auth: { state: 'signed_out' } }),
    });
    renderHook(() => useKernelEvents('head', 50, factory));
    await act(async () => {
      FakeSource.opened[0].closeFromServer();
      await Promise.resolve();
    });
    await act(async () => {
      vi.advanceTimersByTime(60_000);
    });
    expect(FakeSource.opened).toHaveLength(1);
  });
});
