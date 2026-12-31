import { Component, useEffect, type ErrorInfo, type ReactNode } from 'react';
import { Link, Navigate, useLocation } from 'react-router-dom';
import { describeRefusal } from '../data/refusals';
import { useSession } from '../data/store';

/** The Mitzo wordmark, or its icon where there is no room, linking home. */
export function MitzoBrand({ className = '', compact }: { className?: string; compact?: boolean }) {
  const classes = ['mitzo-brand', compact && 'mitzo-brand--compact', className];
  return (
    <Link to="/" className={classes.filter(Boolean).join(' ')} aria-label="Mitzo home">
      <img src={compact ? '/mitzo-icon.png' : '/mitzo-wordmark.png'} alt="" aria-hidden="true" />
    </Link>
  );
}

/** A full-screen status line, inside the safe area. */
export function Status({ children }: { children: ReactNode }) {
  return (
    <div className="auth-status" role="status">
      {children}
    </div>
  );
}

/** Shows its children only to a signed-in device; otherwise the sign-in screen. */
export function RequireSignIn({ children }: { children: ReactNode }) {
  const auth = useSession((s) => s.auth);
  const check = useSession((s) => s.check);
  const location = useLocation();
  useEffect(() => {
    if (auth.state === 'checking') void check();
  }, [auth.state, check]);
  if (auth.state === 'checking') return <Status>Opening Mitzo…</Status>;
  if (auth.state === 'unavailable') {
    const { text, next } = describeRefusal(auth.reason);
    return (
      <div className="auth-status" role="alert">
        <p>
          {text} {next}
        </p>
        <button type="button" className="btn-primary" onClick={() => void check()}>
          Try again
        </button>
      </div>
    );
  }
  if (auth.state === 'signed_out') {
    const returnTo = location.pathname + location.search;
    return <Navigate to={`/sign-in?returnTo=${encodeURIComponent(returnTo)}`} replace />;
  }
  return <>{children}</>;
}

interface BoundaryState {
  error: Error | null;
}

/** A render failure shows what happened and a way back, never a blank page. */
export class ErrorBoundary extends Component<{ children: ReactNode }, BoundaryState> {
  state: BoundaryState = { error: null };

  static getDerivedStateFromError(error: Error): BoundaryState {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error('[mitzo] render failed', {
      stage: 'render',
      code: 'error_boundary',
      name: error.name,
      componentStack: info.componentStack,
    });
  }

  render() {
    if (!this.state.error) return this.props.children;
    return (
      <div className="auth-status" role="alert">
        <p>Something went wrong: {this.state.error.message || 'an unexpected error'}.</p>
        <button type="button" className="btn-primary" onClick={() => window.location.reload()}>
          Reload
        </button>
      </div>
    );
  }
}
