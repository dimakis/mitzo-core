// A panel that a button opens closes on a tap outside both, and on Escape,
// which gives the button its focus back.

import { useEffect, type RefObject } from 'react';

export function useDismiss(
  open: boolean,
  trigger: RefObject<HTMLElement | null>,
  panel: RefObject<HTMLElement | null>,
  /** Stable, or the listeners are put back at every render. */
  close: () => void,
) {
  useEffect(() => {
    if (!open) return;
    const outside = (e: PointerEvent) => {
      const path = e.composedPath();
      if (!path.some((n) => n === trigger.current || n === panel.current)) close();
    };
    const escape = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented) return;
      close();
      trigger.current?.focus({ preventScroll: true });
    };
    document.addEventListener('pointerdown', outside, true);
    document.addEventListener('keydown', escape);
    return () => {
      document.removeEventListener('pointerdown', outside, true);
      document.removeEventListener('keydown', escape);
    };
  }, [open, trigger, panel, close]);
}
