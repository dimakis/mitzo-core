// The way back from an item, as today's item navigation keeps it: the
// pages passed on the way to it, kept with its place in the browser's history.
// An item opened by its address has none, and goes back to the tree.

import { useLocation } from 'react-router-dom';

interface Trail {
  trail: string[];
}

function read(state: unknown): string[] {
  const trail = (state as Partial<Trail> | null)?.trail;
  return Array.isArray(trail) && trail.every((p) => typeof p === 'string') ? trail : [];
}

/** Where Back goes, and what a link onwards to an item carries. */
export function useTrail(): { back: string; backState: Trail; onward: Trail } {
  const { pathname, state } = useLocation();
  const trail = read(state);
  return {
    back: trail.at(-1) ?? '/work',
    backState: { trail: trail.slice(0, -1) },
    onward: { trail: [...trail, pathname] },
  };
}

export const itemPath = (id: string) => `/work/${encodeURIComponent(id)}`;
