import { useEffect, useRef, useState } from 'react';
import { openEventStream, type EventSourceFactory, type KernelEvent } from './events';
import { useSession } from './store';

/**
 * The kernel's events from `after` onwards, keeping the last `keep`. Ends
 * the device's signed-in state when the stream says its login ended. The
 * stream's own reconnects resume from the last cursor received.
 */
export function useKernelEvents(
  after: string,
  keep = 50,
  factory?: EventSourceFactory,
): KernelEvent[] {
  const [events, setEvents] = useState<KernelEvent[]>([]);
  const setKernel = useSession((s) => s.setKernel);
  const loginEnded = useSession((s) => s.loginEnded);
  const lastCursor = useRef(after);

  useEffect(() => {
    const close = openEventStream(
      lastCursor.current,
      {
        onEvent(e) {
          lastCursor.current = e.cursor;
          setEvents((prev) => [...prev, e].slice(-keep));
        },
        onStatus: setKernel,
        onEnd(end) {
          if (end.kind === 'login') loginEnded({ source: 'gateway', code: end.code });
          else if (end.kind === 'refused') setKernel({ state: 'unreachable', code: end.refusal.code });
          else void useSession.getState().check();
        },
      },
      factory,
    );
    return close;
  }, [keep, factory, setKernel, loginEnded]);

  return events;
}
