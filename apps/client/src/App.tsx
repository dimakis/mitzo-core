import { lazy, Suspense, type ReactNode } from 'react';
import { BrowserRouter, Navigate, Route, Routes } from 'react-router-dom';
import { ErrorBoundary, RequireSignIn, Status } from './components/shell';
import { Home } from './pages/Home';
import { SignIn } from './pages/SignIn';

// The Work screens, with their styles, load when first shown (FE-09).
const Work = lazy(() => import('./pages/Work').then((m) => ({ default: m.Work })));
const WorkItem = lazy(() => import('./pages/WorkItem').then((m) => ({ default: m.WorkItem })));

function Signed({ children }: { children: ReactNode }) {
  return (
    <RequireSignIn>
      <Suspense fallback={<Status>Opening Mitzo…</Status>}>{children}</Suspense>
    </RequireSignIn>
  );
}

export function App() {
  return (
    <ErrorBoundary>
      <BrowserRouter>
        <Routes>
          <Route path="/sign-in" element={<SignIn />} />
          <Route
            path="/"
            element={
              <RequireSignIn>
                <Home />
              </RequireSignIn>
            }
          />
          <Route
            path="/work"
            element={
              <Signed>
                <Work />
              </Signed>
            }
          />
          <Route
            path="/work/:itemId"
            element={
              <Signed>
                <WorkItem />
              </Signed>
            }
          />
          <Route path="*" element={<Navigate to="/" replace />} />
        </Routes>
      </BrowserRouter>
    </ErrorBoundary>
  );
}
