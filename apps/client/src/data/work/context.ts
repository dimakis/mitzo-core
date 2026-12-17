// How screens reach the Work controller: the app's own, or one a test
// provides over a stub service.

import { createContext, useContext, useEffect } from 'react';
import { useWork, type WorkState, type WorkStore } from './store';

const WorkContext = createContext<WorkStore>(useWork);

/** Provides a Work controller to the screens below it (tests use their own). */
export const WorkProvider = WorkContext.Provider;

/** Selects from the Work controller. */
export function useWorkState<T>(select: (s: WorkState) => T): T {
  return useContext(WorkContext)(select);
}

/**
 * Reads what is on screen again when the page comes back into view: the
 * owner returning to the app, or to this tab, sees what other writers changed
 * meanwhile. Event-driven, never on a timer.
 */
export function useRevalidateOnReturn() {
  const store = useContext(WorkContext);
  useEffect(() => {
    let inFlight = false;
    const again = () => {
      if (document.visibilityState !== 'visible' || inFlight) return;
      inFlight = true;
      void store
        .getState()
        .revalidate()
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
  }, [store]);
}
