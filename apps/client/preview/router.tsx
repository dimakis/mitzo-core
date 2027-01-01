// The preview can't change its address, so its build puts this in place of
// `react-router-dom`: the same router, with the address kept in memory.

import type { ReactNode } from 'react';
import { MemoryRouter } from 'react-router-dom';

export * from 'react-router-dom';

let first = '/';

/** The page the preview opens on. */
export function setFirstPath(path: string) {
  first = path;
}

export function BrowserRouter({ children }: { children?: ReactNode }) {
  return <MemoryRouter initialEntries={[first]}>{children}</MemoryRouter>;
}
