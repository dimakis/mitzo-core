import { describe, expect, it, vi } from 'vitest';
import { openEventStream, parseKernelEvent, type EventSourceLike } from './events';
import { createGateway } from './gateway';
import { createSessionStore } from './store';
import { FakeOutbox } from './chat/test-fixtures';

function response(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });
}

describe('the gateway', () => {
  it('signs in with a JSON body on this origin', async () => {
    const fetchImpl = vi.fn(async () =>
      response(200, { device: 'iPhone', expires_at: 1_000 }),
    ) as unknown as typeof fetch;
    const r = await createGateway(fetchImpl).signIn('pass phrase here', 'iPhone');
    expect(r).toEqual({ ok: true, value: { device: 'iPhone', expiresAt: 1_000 } });
    const [url, init] = (fetchImpl as unknown as ReturnType<typeof vi.fn>).mock.calls[0];
    expect(url).toBe('/api/sign-in');
    expect(init.method).toBe('POST');
    expect(init.credentials).toBe('same-origin');
    expect(init.headers['Content-Type']).toBe('application/json');
    expect(JSON.parse(init.body)).toEqual({ passphrase: 'pass phrase here', device: 'iPhone' });
  });

  it("returns the gateway's and the kernel's refusals as they are", async () => {
    const gw = createGateway(
      vi.fn(async () => response(401, { gateway: { code: 'login_expired' } })) as never,
    );
    expect(await gw.me()).toEqual({
      ok: false,
      refusal: { source: 'gateway', code: 'login_expired' },
    });
    const k = createGateway(
      vi.fn(async () => response(409, { refused: { code: 'stale', detail: 'd' } })) as never,
    );
    expect(await k.command({ id: 'c1' })).toEqual({
      ok: false,
      refusal: { source: 'command', code: 'stale', detail: 'd' },
    });
  });

  it('reads the sessions and one session with their cursor; a kernel refusal is a read refusal', async () => {
    const fetchImpl = vi.fn(async (url: string) =>
      url === '/api/sessions'
        ? response(200, { result: { cursor: 'c1.9.0', sessions: [{ session: '1' }] } })
        : url === '/api/sessions/7'
          ? response(200, { result: { cursor: 'c1.9.1', session: { session: '7' } } })
          : response(404, { refused: { code: 'unknown_session' } }),
    ) as unknown as typeof fetch;
    const gw = createGateway(fetchImpl);
    expect(await gw.sessions()).toEqual({
      ok: true,
      value: { cursor: 'c1.9.0', value: [{ session: '1' }] },
    });
    expect(await gw.session('7')).toEqual({
      ok: true,
      value: { cursor: 'c1.9.1', value: { session: '7' } },
    });
    expect(await gw.session('8')).toEqual({
      ok: false,
      refusal: { source: 'read', code: 'unknown_session' },
    });
    const odd = createGateway(
      vi.fn(async () => response(200, { result: { sessions: [] } })) as never,
    );
    expect(await odd.sessions()).toEqual({
      ok: false,
      refusal: { source: 'network', code: 'unexpected_answer' },
    });
  });

  it('opens one session’s events with the session filter', () => {
    const urls: string[] = [];
    const close = openEventStream(
      'start',
      { onEvent: () => {}, onStatus: () => {}, onEnd: () => {} },
      (url) => {
        urls.push(url);
        return {
          readyState: 1,
          onerror: null,
          addEventListener: () => {},
          close: () => {},
        } as EventSourceLike;
      },
      '7',
    );
    close();
    expect(urls).toEqual(['/api/events?after=start&session=7']);
  });

  it('sends a command as made and returns its result', async () => {
    const envelope = { id: 'c1', owner: 'o', generation: 1, command: { type: 'x' } };
    const fetchImpl = vi.fn(async () => response(200, { result: { answer: 'admitted' } }));
    const r = await createGateway(fetchImpl as never).command(envelope);
    expect(r).toEqual({ ok: true, value: { answer: 'admitted' } });
    expect(JSON.parse((fetchImpl.mock.calls[0] as unknown as [string, RequestInit])[1].body as string)).toEqual(
      envelope,
    );
  });

  it('says when the gateway cannot be reached', async () => {
    const gw = createGateway(
      vi.fn(async () => {
        throw new TypeError('offline');
      }) as never,
    );
    expect(await gw.me()).toEqual({
      ok: false,
      refusal: { source: 'network', code: 'unreachable' },
    });
  });
});

describe('the store', () => {
  it('a wrong passphrase leaves the device signed out with the refusal', async () => {
    const store = createSessionStore({
      signIn: async () => ({ ok: false, refusal: { source: 'gateway', code: 'sign_in_refused' } }),
      signOut: async () => ({ ok: true, value: null }),
      me: async () => ({ ok: false, refusal: { source: 'gateway', code: 'not_signed_in' } }),
      command: async () => ({ ok: true, value: null }),
      sessions: async () => ({ ok: false, refusal: { source: 'network', code: 'unreachable' } }),
      session: async () => ({ ok: false, refusal: { source: 'network', code: 'unreachable' } }),
      turns: async () => ({ ok: false, refusal: { source: 'network', code: 'unreachable' } }),
      registerPush: async () => ({ ok: true, value: null }),
      devices: async () => ({ ok: true, value: [] }),
      removeDevice: async () => ({ ok: true, value: null }),
      renewLogin: async () => ({ ok: true, value: { device: 'd', expiresAt: 0 } }),
      needsYou: async () => ({ ok: false, refusal: { source: 'network', code: 'unreachable' } }),
      ...new FakeOutbox().gateway(),
      dismissNeedsYou: async () => ({ ok: false, refusal: { source: 'network', code: 'unreachable' } }),
    });
    await store.getState().check();
    expect(store.getState().auth.state).toBe('signed_out');
    expect(await store.getState().signIn('wrong', 'iPhone')).toBe(false);
    expect(store.getState().signInRefusal).toEqual({ source: 'gateway', code: 'sign_in_refused' });
    expect(store.getState().auth.state).toBe('signed_out');
  });
});

class FakeSource implements EventSourceLike {
  readyState = 1;
  onerror: ((e: Event) => void) | null = null;
  closed = false;
  url: string;
  listeners = new Map<string, (e: MessageEvent<string>) => void>();
  constructor(url: string) {
    this.url = url;
  }
  addEventListener(type: string, l: (e: MessageEvent<string>) => void) {
    this.listeners.set(type, l);
  }
  close() {
    this.closed = true;
    this.readyState = 2;
  }
  emit(type: string, data: string, lastEventId = '') {
    this.listeners.get(type)?.(new MessageEvent(type, { data, lastEventId }));
  }
}

describe('the event stream', () => {
  it('reads known and unknown events without throwing', () => {
    const known = parseKernelEvent(
      'c1.1.0',
      JSON.stringify({ cursor: 'c1.1.0', type: 'session.open', session: '7', session_revision: 2 }),
    );
    expect(known).toMatchObject({
      cursor: 'c1.1.0',
      type: 'session.open',
      known: true,
      session: '7',
      sessionRevision: 2,
    });
    expect(parseKernelEvent('c1.2.0', JSON.stringify({ type: 'future.thing' }))).toMatchObject({
      cursor: 'c1.2.0',
      type: 'future.thing',
      known: false,
    });
    expect(parseKernelEvent('c1.3.0', '{not json')).toMatchObject({ known: false });
    expect(parseKernelEvent('c1.4.0', 'null')).toMatchObject({ type: '(no type)', known: false });
  });

  it('follows from a cursor, reports unknown events and ends when the login ends', () => {
    let source!: FakeSource;
    const seen: string[] = [];
    const unknown: string[] = [];
    const ends: unknown[] = [];
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    openEventStream(
      'c1.5.0',
      {
        onEvent: (e) => seen.push(e.type),
        onStatus: () => {},
        onUnknown: (e) => unknown.push(e.type),
        onEnd: (e) => ends.push(e),
      },
      (url) => (source = new FakeSource(url)),
    );
    expect(source.url).toBe('/api/events?after=c1.5.0');
    source.emit('kernel', JSON.stringify({ cursor: 'c1.6.0', type: 'turn.started' }), 'c1.6.0');
    source.emit('kernel', JSON.stringify({ cursor: 'c1.7.0', type: 'later.kind' }), 'c1.7.0');
    expect(seen).toEqual(['turn.started', 'later.kind']);
    expect(unknown).toEqual(['later.kind']);
    expect(warn).toHaveBeenCalled();
    source.emit('login', JSON.stringify({ code: 'login_expired' }));
    expect(ends).toEqual([{ kind: 'login', code: 'login_expired' }]);
    expect(source.closed).toBe(true);
    warn.mockRestore();
  });

  it("ends with the kernel's read refusal", () => {
    let source!: FakeSource;
    const ends: unknown[] = [];
    openEventStream(
      'c1.99.0',
      { onEvent: () => {}, onStatus: () => {}, onEnd: (e) => ends.push(e) },
      (url) => (source = new FakeSource(url)),
    );
    source.emit('refused', JSON.stringify({ code: 'cursor_ahead' }));
    expect(ends).toEqual([{ kind: 'refused', refusal: { source: 'read', code: 'cursor_ahead' } }]);
  });
});
