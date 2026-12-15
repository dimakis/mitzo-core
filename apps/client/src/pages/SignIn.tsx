import { useState, type FormEvent } from 'react';
import { Navigate, useNavigate, useSearchParams } from 'react-router-dom';
import { MitzoBrand } from '../components/shell';
import { describeRefusal } from '../data/refusals';
import { useSession } from '../data/store';
import type { Refusal } from '../data/gateway';

/** A path on this site only: never another origin. */
export function safeReturnPath(raw: string | null): string {
  return raw && raw.startsWith('/') && !raw.startsWith('//') && !raw.includes('\\') ? raw : '/';
}

/** A default name for this device, which the owner can change. */
function defaultDeviceName(): string {
  const ua = navigator.userAgent;
  if (/iPhone/.test(ua)) return 'iPhone';
  if (/iPad/.test(ua)) return 'iPad';
  if (/Android/.test(ua)) return 'Android phone';
  if (/Macintosh/.test(ua)) return 'Mac';
  return 'This device';
}

function RefusalLine({ refusal }: { refusal: Refusal }) {
  const { text, next } = describeRefusal(refusal);
  return (
    <p className="refusal" role="alert">
      {text} <span className="refusal-next">{next}</span>
    </p>
  );
}

export function SignIn() {
  const [passphrase, setPassphrase] = useState('');
  const [device, setDevice] = useState(defaultDeviceName);
  const auth = useSession((s) => s.auth);
  const signingIn = useSession((s) => s.signingIn);
  const refusal = useSession((s) => s.signInRefusal);
  const signIn = useSession((s) => s.signIn);
  const navigate = useNavigate();
  const [params] = useSearchParams();
  const returnTo = safeReturnPath(params.get('returnTo'));

  if (auth.state === 'signed_in') return <Navigate to={returnTo} replace />;
  // Why this device was signed out (for example, its login expired), shown
  // until the owner tries again.
  const shown =
    refusal ??
    (auth.state === 'signed_out' && auth.reason && auth.reason.code !== 'not_signed_in'
      ? auth.reason
      : null);

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    if (await signIn(passphrase, device.trim())) {
      setPassphrase('');
      navigate(returnTo, { replace: true });
    }
  }

  return (
    <div className="login-page">
      <form onSubmit={handleSubmit} className="login-form">
        <MitzoBrand className="login-brand" />
        <h1 className="sr-only">Sign in to Mitzo</h1>
        <input
          type="password"
          placeholder="Passphrase"
          aria-label="Passphrase"
          autoComplete="current-password"
          value={passphrase}
          onChange={(e) => setPassphrase(e.target.value)}
          autoFocus
          required
        />
        <label>
          This device’s name
          <input
            type="text"
            value={device}
            maxLength={80}
            onChange={(e) => setDevice(e.target.value)}
            required
          />
        </label>
        <button type="submit" className="btn-primary" disabled={signingIn || !passphrase}>
          {signingIn ? 'Signing in…' : 'Sign in'}
        </button>
        {shown && <RefusalLine refusal={shown} />}
      </form>
    </div>
  );
}
