// Whether the window is wide enough for the desktop layout: today's breakpoint.

import { useSyncExternalStore } from 'react';

const WIDE = '(min-width: 768px)';

const query = () => (typeof window.matchMedia === 'function' ? window.matchMedia(WIDE) : undefined);

function subscribe(changed: () => void) {
  const wide = query();
  wide?.addEventListener('change', changed);
  return () => wide?.removeEventListener('change', changed);
}

export function useDesktop(): boolean {
  return useSyncExternalStore(subscribe, () => query()?.matches ?? false);
}
