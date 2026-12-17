import { Link } from 'react-router-dom';
import { MitzoBrand } from '../components/shell';
import { describeRefusal } from '../data/refusals';
import { useSession } from '../data/store';
import { useKernelEvents, type StreamState } from '../data/use-kernel-events';
import type { KernelStatus, Refusal } from '../data/gateway';

function kernelLine(k: KernelStatus | null): string {
  if (!k || k.state === 'connecting') return 'Connecting to the kernel…';
  if (k.state === 'connected') return 'Connected to the kernel.';
  return describeRefusal({ source: 'gateway', code: k.code }).text;
}

/** What the event stream is doing, when it is not simply live. */
function streamLine(s: StreamState): string | null {
  if (s.state === 'live') return null;
  if (s.state === 'reopening') {
    return `The event stream closed; opening it again in ${Math.ceil(s.inMs / 1000)} s.`;
  }
  const { text, next } = describeRefusal(s.refusal);
  return `The event stream stopped: ${text} ${next}`;
}

function RefusalLine({ refusal }: { refusal: Refusal }) {
  const { text, next } = describeRefusal(refusal);
  return (
    <p className="refusal" role="alert">
      {text} <span className="refusal-next">{next}</span>
    </p>
  );
}

/**
 * Signed in. The chat screens replace this when they are ported (steps I4
 * and I5); until then it shows the login, the kernel connection and the
 * kernel's events as they arrive, so the stream can be checked on a phone.
 */
export function Home() {
  const auth = useSession((s) => s.auth);
  const kernel = useSession((s) => s.kernel);
  const signOut = useSession((s) => s.signOut);
  const signOutRefusal = useSession((s) => s.signOutRefusal);
  const { events, stream } = useKernelEvents('head');
  if (auth.state !== 'signed_in') return null;
  const streamText = streamLine(stream);
  return (
    <main className="home-page">
      <header>
        <MitzoBrand />
        <Link to="/work">Work</Link>
        <button type="button" onClick={() => void signOut()}>
          Sign out
        </button>
      </header>
      {signOutRefusal && <RefusalLine refusal={signOutRefusal} />}
      <p className="home-status">
        Signed in as {auth.device} until {new Date(auth.expiresAt).toLocaleString()}.
        <br />
        {kernelLine(kernel)}
      </p>
      {streamText && (
        <p className="refusal" role="status">
          {streamText}
        </p>
      )}
      <section aria-label="Kernel events">
        {events.length === 0 ? (
          <p className="home-status">No events since this page opened.</p>
        ) : (
          <ol className="event-list">
            {events.map((e) => (
              <li key={e.cursor} className={e.known ? undefined : 'unknown'}>
                {e.cursor} {e.known ? e.type : `Unknown event (${e.type})`}
              </li>
            ))}
          </ol>
        )}
      </section>
    </main>
  );
}
