// Needs you (docs/app.md section 4.2): the list the gateway keeps, read
// again whenever the device's one event stream moves on. No polling
// (FE-12): a read is made when the chat controller's cursor advances or the
// kernel connection changes, and asks for the list as of that cursor, so
// the gateway answers once its index has caught up with what this device
// has seen. One read at a time; a cursor that arrives during a read is read
// next.

import { create } from 'zustand';
import { useChat } from '../chat/store';
import {
  createGateway,
  type Gateway,
  type NeedsYouView,
  type Refusal,
  type Result,
} from '../gateway';
import { useSession } from '../store';

export interface NeedsYouState {
  /** The last list the gateway gave, or null before the first. */
  view: NeedsYouView | null;
  /** Why the last read failed: the list shown is the one before it. */
  failure: Refusal | null;
  /** The number of the read that gave `view` (reads are numbered from 1 as they start). */
  readSeq: number;
  /**
   * The number the next read to start will have. A read asked for now starts
   * with this number or, if one is out, right after it with this number.
   */
  nextReadSeq(): number;
  /** Reads the list as of `after` (a kernel cursor this device has seen). */
  refresh(after?: string): Promise<void>;
  /** Reads again whenever the chat stream moves on. Returns a function that stops. */
  follow(): () => void;
  /** Items being dismissed, and why a dismissal failed. */
  dismissing: Record<string, 'sending' | Refusal>;
  /** Dismisses a finished item ("Not needed"); then reads the list again. */
  dismiss(id: string): Promise<boolean>;
}

export interface NeedsYouDeps {
  gateway?: Gateway;
}

export function createNeedsYouStore(deps: NeedsYouDeps = {}) {
  const gateway = deps.gateway ?? createGateway();
  return create<NeedsYouState>()((set, get) => {
    let inflight = false;
    /** The newest cursor asked for while a read was out. */
    let pending: string | null = null;
    /** How many reads have started. */
    let started = 0;
    /** Moves on when following stops: a read from before then is not applied. */
    let generation = 0;

    function apply(r: Result<NeedsYouView>, after: string, seq: number) {
      if (r.ok) {
        set({ view: r.value, failure: null, readSeq: seq });
        return;
      }
      const refusal = r.refusal;
      if (
        refusal.source === 'gateway' &&
        (refusal.code === 'not_signed_in' || refusal.code === 'login_expired')
      ) {
        useSession.getState().loginEnded(refusal);
      }
      console.warn('[mitzo] needs-you read failed', {
        stage: 'needs_you_read',
        source: refusal.source,
        code: refusal.code,
        after,
      });
      set({ failure: refusal });
    }

    async function read(after: string) {
      if (inflight) {
        pending = after;
        return;
      }
      inflight = true;
      started += 1;
      const mine = started;
      const gen = generation;
      try {
        const r = await gateway.needsYou(after);
        // A read from before following stopped is not applied. The read
        // queued behind it (a new follow's) is still made, below.
        if (gen === generation) apply(r, after, mine);
      } finally {
        inflight = false;
      }
      const next = pending;
      pending = null;
      if (next !== null) await read(next);
    }

    const setDismissing = (id: string, v: 'sending' | Refusal | null) =>
      set((s) => {
        const dismissing = { ...s.dismissing };
        if (v) dismissing[id] = v;
        else delete dismissing[id];
        return { dismissing };
      });

    return {
      view: null,
      failure: null,
      readSeq: 0,
      nextReadSeq: () => started + 1,
      dismissing: {},
      refresh: (after = 'start') => read(after),
      async dismiss(id) {
        if (get().dismissing[id] === 'sending') return false;
        setDismissing(id, 'sending');
        const r = await gateway.dismissNeedsYou(id);
        if (!r.ok) {
          console.warn('[mitzo] needs-you dismissal failed', {
            stage: 'needs_you_dismiss',
            source: r.refusal.source,
            code: r.refusal.code,
            item: id,
          });
          setDismissing(id, r.refusal);
          return false;
        }
        setDismissing(id, null);
        await read(useChat.getState().cursor);
        return true;
      },
      follow() {
        void get().refresh(useChat.getState().cursor);
        const offChat = useChat.subscribe((s, prev) => {
          if (s.cursor !== prev.cursor) void get().refresh(s.cursor);
        });
        // A new kernel status reads again; signing out clears it, and reads nothing.
        const offKernel = useSession.subscribe((s, prev) => {
          if (s.kernel !== prev.kernel && s.kernel !== null) {
            void get().refresh(useChat.getState().cursor);
          }
        });
        return () => {
          offChat();
          offKernel();
          // Stopped (signed out, or the screens unmounted): nothing read
          // before now is applied, nothing queued is read, and the list is
          // not shown to whoever signs in next until it is read again.
          generation += 1;
          pending = null;
          set({ view: null, failure: null });
        };
      },
    };
  });
}

/** The app's Needs-you list. */
export const useNeedsYou = createNeedsYouStore();

/** The count the tab shows: always the length of the list shown. */
export function needsYouCount(s: Pick<NeedsYouState, 'view'>): number {
  return s.view?.items.length ?? 0;
}
