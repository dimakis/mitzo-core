// The frame round every signed-in screen, from today's
// components/DesktopShell.tsx: on a phone the screen over the tab bar; in a wide
// window the navigation, the chat list beside a chat, and the same screen in
// what is left. The screen keeps its place in the tree, so a window made wider or
// narrower keeps it mounted, with its scroll and its half-written form. The
// parts beside it load only in a wide window (FE-09).

import { lazy, Suspense, type ReactNode } from 'react';
import { useDesktop } from './desktop/useDesktop';
import { MainNav } from './MainNav';
import { Status } from './shell';

const DesktopSide = lazy(() =>
  import('./desktop/DesktopSide').then((m) => ({ default: m.DesktopSide })),
);

export function AppShell({ children }: { children: ReactNode }) {
  const desktop = useDesktop();
  const opening = <Status>Opening Mitzo…</Status>;
  return (
    <div className={desktop ? 'desktop-shell' : 'phone-shell'}>
      <Suspense fallback={opening}>
        {desktop && <DesktopSide />}
        <div className={desktop ? 'desktop-center' : undefined}>
          <Suspense fallback={opening}>{children}</Suspense>
        </div>
        {!desktop && <MainNav />}
      </Suspense>
    </div>
  );
}
