import { BrowserRouter, Navigate, Route, Routes } from 'react-router-dom';
import { ErrorBoundary, RequireSignIn } from './components/shell';
import { Home } from './pages/Home';
import { SignIn } from './pages/SignIn';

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
          <Route path="*" element={<Navigate to="/" replace />} />
        </Routes>
      </BrowserRouter>
    </ErrorBoundary>
  );
}
