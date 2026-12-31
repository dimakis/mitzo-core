// A layout choice kept on this device, from today's
// hooks/useLayoutPreference.ts. One that cannot be read or kept still applies
// until the page is left, and the layout says so.

import { useState } from 'react';

function report(stage: 'read' | 'write', key: string, cause: unknown) {
  console.warn('[mitzo] layout preference unavailable', {
    stage: `layout_preference_${stage}`,
    code: 'layout_preference_unavailable',
    key,
    name: (cause as { name?: string } | null)?.name ?? 'UnknownError',
  });
}

export function useLayoutPreference<T>(key: string, fallback: T, decode: (raw: string) => T) {
  const [state, setState] = useState(() => {
    try {
      const saved = localStorage.getItem(key);
      return { value: saved === null ? fallback : decode(saved), kept: true };
    } catch (cause) {
      report('read', key, cause);
      return { value: fallback, kept: false };
    }
  });
  const save = (value: T) => {
    let kept = true;
    try {
      localStorage.setItem(key, JSON.stringify(value));
    } catch (cause) {
      kept = false;
      // Said once: dragging a divider saves many times.
      if (state.kept) report('write', key, cause);
    }
    setState({ value, kept });
  };
  return [state.value, save, state.kept] as const;
}
