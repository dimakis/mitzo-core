import { useEffect, useRef, useState } from 'react';
import { openEventStream, type EventSourceFactory, type KernelEvent } from './events';
import type { Refusal } from './gateway';
import { useSession } from './store';

/** The stream as the screen shows it. */
export type StreamState =
  /** Open, or reconnecting by itself (EventSource resumes from its cursor). */
  | { state: 'live' }
  /** Closed by the gateway; opening again from the last cursor after `inMs`. */
  | { state: 'reopening'; inMs: number }
  /** The kernel refused the read; it will not be retried. */
  | { state: 'refused'; refusal: Refusal };

/** The longest wait before reopening a closed stream. */
export const MAX_REOPEN_MS = 30_000;
const FIRST_REOPEN_MS = 1_000;

/**
 * The kernel's events from `after` onwards, keeping the last `keep`, and the
 * stream's state. A stream the gateway closes is reopened from the last
 * cursor received, with a growing wait, while the device is still signed in;
 * a login that ended signs the device out; a kernel read refusal is kept as
 * the stream's own state, never as the kernel's connection status.
 */
export function useKernelEvents(
  after: string,
  keep = 50,
  factory?: EventSourceFactory,
): { events: KernelEvent[]; stream: StreamState } {
  const [events, setEvents] = useState<KernelEvent[]>([]);
  const [stream, setStream] = useState<StreamState>({ state: 'live' });
  // Bumped to open the stream again; the effect depends on it.
  const [opening, setOpening] = useState(0);
  const setKernel = useSession((s) => s.setKernel);
  const loginEnded = useSession((s) => s.loginEnded);
  const lastCursor = useRef(after);
  const backoff = useRef(FIRST_REOPEN_MS);

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let cancelled = false;
    setStream({ state: 'live' });
    const close = openEventStream(
      lastCursor.current,
      {
        onEvent(e) {
          lastCursor.current = e.cursor;
          backoff.current = FIRST_REOPEN_MS;
          setEvents((prev) => [...prev, e].slice(-keep));
        },
        onStatus: setKernel,
        onEnd(end) {
          if (end.kind === 'login') {
            loginEnded({ source: 'gateway', code: end.code });
            return;
          }
          if (end.kind === 'refused') {
            setStream({ state: 'refused', refusal: end.refusal });
            return;
          }
          // Closed by the gateway (for example, it restarted). If the device
          // is still signed in, open again from the last cursor.
          void useSession
            .getState()
            .check()
            .then(() => {
              if (cancelled || useSession.getState().auth.state !== 'signed_in') return;
              const wait = backoff.current;
              backoff.current = Math.min(wait * 2, MAX_REOPEN_MS);
              setStream({ state: 'reopening', inMs: wait });
              timer = setTimeout(() => setOpening((n) => n + 1), wait);
            });
        },
      },
      factory,
    );
    return () => {
      cancelled = true;
      if (timer !== undefined) clearTimeout(timer);
      close();
    };
  }, [keep, factory, setKernel, loginEnded, opening]);

  return { events, stream };
}
