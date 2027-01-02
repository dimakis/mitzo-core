// The parts of the chat list that load when they are first shown (FE-09): the
// last messages bring the markdown reader, and the pane is only for a wide window.

import { lazy, Suspense, type ComponentProps } from 'react';

const Messages = lazy(() => import('./LastMessages').then((m) => ({ default: m.LastMessages })));
const Pane = lazy(() => import('./ChatPane').then((m) => ({ default: m.ChatPane })));

export function LastMessages(props: ComponentProps<typeof Messages>) {
  return (
    <Suspense fallback={<p role="status">Loading preview…</p>}>
      <Messages {...props} />
    </Suspense>
  );
}

export function ChatPane(props: ComponentProps<typeof Pane>) {
  return (
    <Suspense fallback={null}>
      <Pane {...props} />
    </Suspense>
  );
}
