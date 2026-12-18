import { lazy, Suspense, useEffect } from 'react';
import { BrowserRouter, Navigate, Outlet, Route, Routes } from 'react-router-dom';
import { ErrorBoundary, RequireSignIn, Status } from './components/shell';
import { useChat } from './data/chat/store';
import { SignIn } from './pages/SignIn';

// Each screen, with its styles, loads when it is first shown (FE-09).
const Chats = lazy(() => import('./pages/Chats').then((m) => ({ default: m.Chats })));
const Chat = lazy(() => import('./pages/Chat').then((m) => ({ default: m.Chat })));
const Work = lazy(() => import('./pages/Work').then((m) => ({ default: m.Work })));
const WorkItem = lazy(() => import('./pages/WorkItem').then((m) => ({ default: m.WorkItem })));
const NewChat = lazy(() => import('./pages/NewChat').then((m) => ({ default: m.NewChat })));

/**
 * The signed-in screens. One event stream serves them all while the device
 * is signed in, so moving between the list and a chat neither reopens it nor
 * reads the log again.
 */
function SignedIn() {
  const follow = useChat((s) => s.follow);
  useEffect(() => follow(), [follow]);
  return (
    <Suspense fallback={<Status>Opening Mitzo…</Status>}>
      <Outlet />
    </Suspense>
  );
}

export function App() {
  return (
    <ErrorBoundary>
      <BrowserRouter>
        <Routes>
          <Route path="/sign-in" element={<SignIn />} />
          <Route
            element={
              <RequireSignIn>
                <SignedIn />
              </RequireSignIn>
            }
          >
            <Route path="/" element={<Chats />} />
            <Route path="/new" element={<NewChat />} />
            <Route path="/chats/:session" element={<Chat />} />
            <Route path="/work" element={<Work />} />
            <Route path="/work/:itemId" element={<WorkItem />} />
          </Route>
          <Route path="*" element={<Navigate to="/" replace />} />
        </Routes>
      </BrowserRouter>
    </ErrorBoundary>
  );
}
