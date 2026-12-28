// The Needs-you store: it reads the list as of the cursor this device has
// seen, again each time the chat stream moves on, one read at a time, and
// keeps the last list when a read fails.

import { afterEach, describe, expect, it, vi } from 'vitest';
import { EMPTY_CHATS } from '../chat/model';
import { useChat } from '../chat/store';
import type { Gateway, NeedsYouView, Result } from '../gateway';
import { useSession } from '../store';
import { createNeedsYouStore, needsYouCount } from './store';
import { approvalItem, storageItem, viewOf } from './test-fixtures';
import { FakeOutbox } from '../chat/test-fixtures';

const unreachable = async (): Promise<Result<never>> => ({
  ok: false,
  refusal: { source: 'network', code: 'unreachable' },
});

function setup(
  answer: (after?: string) => Promise<Result<NeedsYouView>>,
  dismissed: (id: string) => Promise<Result<null>> = async () => ({ ok: true, value: null }),
) {
  const asked: (string | undefined)[] = [];
  const gateway: Gateway = {
    signIn: unreachable,
    signOut: unreachable,
    me: unreachable,
    command: unreachable,
    dismissNeedsYou: dismissed,
    sessions: unreachable,
    session: unreachable,
    turns: unreachable,
    registerPush: unreachable,
    devices: unreachable,
    removeDevice: unreachable,
    renewLogin: unreachable,
    async needsYou(after) {
      asked.push(after);
      return answer(after);
    },
    ...new FakeOutbox().gateway(),
  };
  return { store: createNeedsYouStore({ gateway }), asked };
}

afterEach(() => {
  useChat.setState({ ...EMPTY_CHATS });
  useSession.setState({ auth: { state: 'checking' }, kernel: null });
  vi.restoreAllMocks();
});

describe('the needs-you store', () => {
  it('reads as of the chat cursor, and again as the stream moves on', async () => {
    const { store, asked } = setup(async (after) => ({
      ok: true,
      value: viewOf([approvalItem()], after ?? 'start'),
    }));
    useChat.setState({ cursor: 'c1.3.0' });
    const stop = store.getState().follow();
    await vi.waitFor(() => expect(store.getState().view?.sources[0].cursor).toBe('c1.3.0'));
    useChat.setState({ cursor: 'c1.4.0' });
    await vi.waitFor(() => expect(store.getState().view?.sources[0].cursor).toBe('c1.4.0'));
    expect(asked).toEqual(['c1.3.0', 'c1.4.0']);
    stop();
    useChat.setState({ cursor: 'c1.5.0' });
    await new Promise((r) => setTimeout(r, 10));
    expect(asked).toHaveLength(2);
  });

  it('makes one read at a time, and reads the newest cursor next', async () => {
    let release: () => void = () => {};
    const gate = new Promise<void>((r) => (release = r));
    const { store, asked } = setup(async (after) => {
      if (after === 'c1.1.0') await gate;
      return { ok: true, value: viewOf([], after) };
    });
    const first = store.getState().refresh('c1.1.0');
    void store.getState().refresh('c1.2.0');
    void store.getState().refresh('c1.3.0');
    release();
    await first;
    expect(asked).toEqual(['c1.1.0', 'c1.3.0']);
    expect(store.getState().view?.sources[0].cursor).toBe('c1.3.0');
  });

  it('keeps the last list when a read fails, and says why', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    let fail = false;
    const { store } = setup(async () =>
      fail
        ? { ok: false, refusal: { source: 'network', code: 'unreachable' } }
        : { ok: true, value: viewOf([approvalItem(), storageItem()]) },
    );
    await store.getState().refresh('c1.7.0');
    fail = true;
    await store.getState().refresh('c1.8.0');
    expect(store.getState().view?.items).toHaveLength(2);
    expect(store.getState().failure).toEqual({ source: 'network', code: 'unreachable' });
    expect(console.warn).toHaveBeenCalledWith(
      '[mitzo] needs-you read failed',
      expect.objectContaining({ stage: 'needs_you_read', code: 'unreachable' }),
    );
  });

  it('an ended login signs the device out', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const { store } = setup(async () => ({
      ok: false,
      refusal: { source: 'gateway', code: 'login_expired' },
    }));
    useSession.setState({ auth: { state: 'signed_in', device: 'iPhone', expiresAt: 1 } });
    await store.getState().refresh();
    expect(useSession.getState().auth.state).toBe('signed_out');
  });

  it('a dismissal reads the list again; a failed one says why and keeps the item', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    let items = [approvalItem(), storageItem()];
    let refuse = false;
    const ids: string[] = [];
    const { store, asked } = setup(
      async () => ({ ok: true, value: viewOf(items) }),
      async (id) => {
        ids.push(id);
        if (refuse) return { ok: false, refusal: { source: 'gateway', code: 'store_unavailable' } };
        items = items.filter((i) => i.id !== id);
        return { ok: true, value: null };
      },
    );
    useChat.setState({ cursor: 'c1.9.0' });
    await store.getState().refresh('c1.9.0');
    expect(await store.getState().dismiss('storage_near_bound')).toBe(true);
    expect(store.getState().view?.items.map((i) => i.id)).toEqual(['approval_waiting:1:g1.1']);
    expect(asked.at(-1)).toBe('c1.9.0');
    refuse = true;
    expect(await store.getState().dismiss('approval_waiting:1:g1.1')).toBe(false);
    expect(store.getState().dismissing['approval_waiting:1:g1.1']).toEqual({
      source: 'gateway',
      code: 'store_unavailable',
    });
    expect(store.getState().view?.items).toHaveLength(1);
    expect(ids).toEqual(['storage_near_bound', 'approval_waiting:1:g1.1']);
  });

  it('a new kernel status reads again; signing out (no status) does not', async () => {
    const { store, asked } = setup(async () => ({ ok: true, value: viewOf([]) }));
    useChat.setState({ cursor: 'c1.2.0' });
    const stop = store.getState().follow();
    await vi.waitFor(() => expect(asked).toHaveLength(1));
    useSession.setState({ kernel: { state: 'unreachable', code: 'kernel_unreachable' } });
    await vi.waitFor(() => expect(asked).toHaveLength(2));
    expect(asked[1]).toBe('c1.2.0');
    useSession.setState({ kernel: null });
    await new Promise((r) => setTimeout(r, 10));
    expect(asked).toHaveLength(2);
    stop();
  });

  it('following again while a stopped read is out still makes and applies the new read', async () => {
    let release: () => void = () => {};
    const gate = new Promise<void>((r) => (release = r));
    const { store, asked } = setup(async (after) => {
      if (after === 'c1.1.0') await gate;
      return { ok: true, value: viewOf([approvalItem()], after) };
    });
    useChat.setState({ cursor: 'c1.1.0' });
    // As StrictMode does on a first load: follow, stop, follow again, with
    // the first read still out.
    store.getState().follow()();
    useChat.setState({ cursor: 'c1.2.0' });
    const stop = store.getState().follow();
    release();
    await vi.waitFor(() => expect(store.getState().view?.sources[0].cursor).toBe('c1.2.0'));
    expect(asked).toEqual(['c1.1.0', 'c1.2.0']);
    stop();
  });

  it('once stopped, a read already out is not applied, a queued one is not made, and the list is cleared', async () => {
    let release: () => void = () => {};
    const gate = new Promise<void>((r) => (release = r));
    const { store, asked } = setup(async (after) => {
      if (after === 'c1.2.0') await gate;
      return { ok: true, value: viewOf([approvalItem()], after) };
    });
    await store.getState().refresh('c1.1.0');
    expect(store.getState().view?.items).toHaveLength(1);
    useChat.setState({ cursor: 'c1.2.0' });
    const stop = store.getState().follow();
    // c1.2.0 is out; c1.3.0 queues behind it.
    useChat.setState({ cursor: 'c1.3.0' });
    stop();
    expect(store.getState().view).toBeNull();
    release();
    await new Promise((r) => setTimeout(r, 10));
    expect(store.getState().view).toBeNull();
    expect(asked).toEqual(['c1.1.0', 'c1.2.0']);
  });

  it('the count is the length of the list', () => {
    expect(needsYouCount({ view: null })).toBe(0);
    expect(needsYouCount({ view: viewOf([approvalItem(), storageItem()]) })).toBe(2);
  });
});
