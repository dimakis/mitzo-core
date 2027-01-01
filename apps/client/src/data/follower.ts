// Following one of the gateway's event streams from a cursor: the kernel's
// events for the chats, a room's entries for a room. One copy of what every
// stream needs: a burst folds in one update, a duplicate is dropped, a
// stream the gateway closed is opened again from the last folded cursor
// after a growing wait, and a login that ended says so.

import type { StreamEnd } from './events';
import type { Refusal } from './gateway';
import { useSession } from './store';

/** The stream as the screens show it. */
export type StreamState =
  /** Not opened yet. */
  | { state: 'idle' }
  /** Open, or reconnecting by itself (EventSource resumes from its cursor). */
  | { state: 'live' }
  /** Closed by the gateway; opening again from the last cursor after `inMs`. */
  | { state: 'reopening'; inMs: number }
  /** The read was refused; it is not retried. */
  | { state: 'refused'; refusal: Refusal };

/** The longest wait before reopening a closed stream. */
export const MAX_REOPEN_MS = 30_000;
const FIRST_REOPEN_MS = 1_000;

/** The gateway codes that pass by themselves: the kernel unreachable, or the gateway's index behind. */
const TRANSIENT_GATEWAY = new Set(['kernel_unreachable', 'index_behind']);

/**
 * A read that failed for a reason that passes (the gateway or the kernel was
 * unreachable, or the gateway's index had not caught up): tried again after a
 * wait. Anything else (a kernel read refusal, a gateway fault that will not
 * clear by itself, an answer this client cannot read) is shown as it is.
 */
export function transient(r: Refusal): boolean {
  if (r.source === 'network') return r.code === 'unreachable';
  return r.source === 'gateway' && TRANSIENT_GATEWAY.has(r.code);
}

/** The gateway's answers that mean this device has no live login. */
export function loginGone(r: Refusal): boolean {
  return r.source === 'gateway' && (r.code === 'not_signed_in' || r.code === 'login_expired');
}

export interface FollowSpec<E extends { cursor: string }> {
  /** What the stream is of, for its log lines. */
  about: Record<string, string>;
  /** Opens the stream after `after`; returns a function that closes it. */
  open(after: string, on: { onEvent(e: E): void; onEnd(end: StreamEnd): void }): () => void;
  /** Whether `cursor` is after `after`. */
  isAfter(cursor: string, after: string): boolean;
  /** The last folded cursor. */
  cursor(): string;
  fold(events: E[]): void;
  setStream(s: StreamState): void;
  /** Runs a flush of queued events. */
  schedule(flush: () => void): void;
  /**
   * Runs before each opening and may refuse it. It is told whether this
   * follower has been stopped meanwhile.
   */
  prepare?(isStopped: () => boolean): Promise<Refusal | null>;
  /**
   * The stream was refused. `true` when the spec has moved its cursor so
   * that opening again can succeed: it is opened again at once.
   */
  onRefused?(refusal: Refusal): boolean;
  /** Runs at each opening. */
  onOpen?(): void;
}

/**
 * Follows one event stream: from `spec.cursor()`, folding bursts in one
 * update, reopening after the last folded cursor when the gateway closes it,
 * while the device is signed in. Returns a function that stops.
 */
export function follow<E extends { cursor: string }>(spec: FollowSpec<E>): () => void {
  let stopped = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let close: () => void = () => {};
  let backoff = FIRST_REOPEN_MS;
  let queue: E[] = [];
  let flushScheduled = false;

  const flush = () => {
    flushScheduled = false;
    if (queue.length === 0) return;
    const events = queue;
    queue = [];
    // The gateway sends only events after the cursor; one that is not is
    // a duplicate, and folding it twice would show it twice.
    let last = spec.cursor();
    const fresh = events.filter((e) => {
      if (spec.isAfter(e.cursor, last)) {
        last = e.cursor;
        return true;
      }
      console.warn('[mitzo] event not after the cursor', {
        stage: 'event_stream',
        code: 'duplicate_event',
        ...spec.about,
        cursor: e.cursor,
        after: last,
      });
      return false;
    });
    if (fresh.length > 0) spec.fold(fresh);
  };

  /** Opens again after a growing wait, if the device is still signed in. */
  const reopenLater = () => {
    void useSession
      .getState()
      .check()
      .then(() => {
        if (stopped || useSession.getState().auth.state !== 'signed_in') return;
        const wait = backoff;
        backoff = Math.min(wait * 2, MAX_REOPEN_MS);
        spec.setStream({ state: 'reopening', inMs: wait });
        timer = setTimeout(() => void open(), wait);
      });
  };

  const open = async () => {
    if (spec.prepare) {
      const refusal = await spec.prepare(() => stopped);
      if (stopped) return;
      if (refusal) {
        if (loginGone(refusal)) {
          useSession.getState().loginEnded(refusal);
        } else if (transient(refusal)) {
          reopenLater();
        } else {
          spec.setStream({ state: 'refused', refusal });
        }
        return;
      }
    }
    spec.setStream({ state: 'live' });
    spec.onOpen?.();
    close = spec.open(spec.cursor(), {
      onEvent(e) {
        backoff = FIRST_REOPEN_MS;
        queue.push(e);
        if (!flushScheduled) {
          flushScheduled = true;
          spec.schedule(flush);
        }
      },
      onEnd(end) {
        flush();
        if (end.kind === 'login') {
          useSession.getState().loginEnded({ source: 'gateway', code: end.code });
          return;
        }
        if (end.kind === 'refused') {
          console.warn('[mitzo] event read refused', {
            stage: 'event_stream',
            code: end.refusal.code,
            ...spec.about,
            cursor: spec.cursor(),
          });
          if (!stopped && spec.onRefused?.(end.refusal)) {
            void open();
            return;
          }
          spec.setStream({ state: 'refused', refusal: end.refusal });
          return;
        }
        // Closed by the gateway (for example, it restarted): open again
        // from the last cursor.
        reopenLater();
      },
    });
  };
  void open();

  return () => {
    stopped = true;
    if (timer !== undefined) clearTimeout(timer);
    close();
    flush();
  };
}
