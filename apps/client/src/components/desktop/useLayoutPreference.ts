// A layout choice kept on this device, from today's
// hooks/useLayoutPreference.ts. One that cannot be read or kept still applies
// until the page is left, and the layout says so. A kept value that makes no
// sense is the default, until the next change replaces it.

import { useState } from 'react';

function report(stage: 'read' | 'decode' | 'write', key: string, cause: unknown) {
  const what = stage === 'decode' ? 'invalid' : 'unavailable';
  console.warn(`[mitzo] layout preference ${what}`, {
    stage: `layout_preference_${stage}`,
    code: `layout_preference_${what}`,
    key,
    name: (cause as { name?: string } | null)?.name ?? 'UnknownError',
  });
}

export function useLayoutPreference<T>(key: string, fallback: T, decode: (raw: string) => T) {
  const [state, setState] = useState(() => {
    let saved: string | null;
    try {
      saved = localStorage.getItem(key);
    } catch (cause) {
      report('read', key, cause);
      return { value: fallback, kept: false };
    }
    try {
      return { value: saved === null ? fallback : decode(saved), kept: true };
    } catch (cause) {
      report('decode', key, cause);
      return { value: fallback, kept: true };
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
