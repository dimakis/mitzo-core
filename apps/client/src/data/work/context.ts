// How screens reach the Work controller: the app's own, or one a test
// provides over a stub service.

import { createContext, useContext, useEffect } from 'react';
import { useWork, type Screen, type WorkState, type WorkStore } from './store';

const WorkContext = createContext<WorkStore>(useWork);

/** Provides a Work controller to the screens below it (tests use their own). */
export const WorkProvider = WorkContext.Provider;

/** Selects from the Work controller. */
export function useWorkState<T>(select: (s: WorkState) => T): T {
  return useContext(WorkContext)(select);
}

/**
 * Reads what this screen shows again when the page comes back into view:
 * the owner returning to the app, or to this tab, sees what other writers
 * changed meanwhile. Only this screen's data is read. Event-driven, never on
 * a timer.
 */
export function useRevalidateOnReturn(screen: Screen) {
  const store = useContext(WorkContext);
  const itemId = screen.kind === 'item' ? screen.itemId : null;
  useEffect(() => {
    const shown: Screen = itemId === null ? { kind: 'tree' } : { kind: 'item', itemId };
    let inFlight = false;
    const again = () => {
      if (document.visibilityState !== 'visible' || inFlight) return;
      inFlight = true;
      void store
        .getState()
        .revalidate(shown)
        .finally(() => {
          inFlight = false;
        });
    };
    window.addEventListener('focus', again);
    document.addEventListener('visibilitychange', again);
    return () => {
      window.removeEventListener('focus', again);
      document.removeEventListener('visibilitychange', again);
    };
  }, [store, itemId]);
}
