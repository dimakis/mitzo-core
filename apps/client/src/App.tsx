import { lazy, useEffect } from 'react';
import { BrowserRouter, Navigate, Outlet, Route, Routes } from 'react-router-dom';
import { KeyNotice } from './components/accounts/KeyNotice';
import { AppShell } from './components/AppShell';
import { ErrorBoundary, RequireSignIn } from './components/shell';
import { useChat } from './data/chat/store';
import { useNeedsYou } from './data/needs-you/store';
import { SignIn } from './pages/SignIn';

// Each screen, with its styles, loads when it is first shown (FE-09).
const Today = lazy(() => import('./pages/Today').then((m) => ({ default: m.Today })));
const Chats = lazy(() => import('./pages/Chats').then((m) => ({ default: m.Chats })));
const Chat = lazy(() => import('./pages/Chat').then((m) => ({ default: m.Chat })));
const Room = lazy(() => import('./pages/Room').then((m) => ({ default: m.Room })));
const Work = lazy(() => import('./pages/Work').then((m) => ({ default: m.Work })));
const WorkItem = lazy(() => import('./pages/WorkItem').then((m) => ({ default: m.WorkItem })));
const Pipelines = lazy(() => import('./pages/Pipelines').then((m) => ({ default: m.Pipelines })));
const Run = lazy(() => import('./pages/Run').then((m) => ({ default: m.Run })));
const NeedsYou = lazy(() => import('./pages/NeedsYou').then((m) => ({ default: m.NeedsYou })));
const NewChat = lazy(() => import('./pages/NewChat').then((m) => ({ default: m.NewChat })));
const Devices = lazy(() => import('./pages/Devices').then((m) => ({ default: m.Devices })));
const Accounts = lazy(() => import('./pages/Accounts').then((m) => ({ default: m.Accounts })));
const More = lazy(() => import('./pages/More').then((m) => ({ default: m.More })));
const Settings = lazy(() => import('./pages/Settings').then((m) => ({ default: m.Settings })));

/**
 * The signed-in screens. One event stream serves them all while the device
 * is signed in, so moving between the list and a chat neither reopens it nor
 * reads the log again.
 */
function SignedIn() {
  const follow = useChat((s) => s.follow);
  useEffect(() => follow(), [follow]);
  // Needs you reads its list again as that one stream moves on.
  const followNeedsYou = useNeedsYou((s) => s.follow);
  useEffect(() => followNeedsYou(), [followNeedsYou]);
  return (
    <>
      <KeyNotice />
      <AppShell>
        <Outlet />
      </AppShell>
    </>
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
            <Route path="/" element={<Today />} />
            <Route path="/chats" element={<Chats />} />
            <Route path="/needs-you" element={<NeedsYou />} />
            <Route path="/new" element={<NewChat />} />
            <Route path="/chats/:session" element={<Chat />} />
            <Route path="/rooms/:room" element={<Room />} />
            <Route path="/work" element={<Work />} />
            <Route path="/work/:itemId" element={<WorkItem />} />
            <Route path="/pipelines" element={<Pipelines />} />
            <Route path="/pipelines/:session" element={<Run />} />
            <Route path="/devices" element={<Devices />} />
            <Route path="/accounts" element={<Accounts />} />
            <Route path="/more" element={<More />} />
            <Route path="/settings" element={<Settings />} />
          </Route>
          <Route path="*" element={<Navigate to="/" replace />} />
        </Routes>
      </BrowserRouter>
    </ErrorBoundary>
  );
}
