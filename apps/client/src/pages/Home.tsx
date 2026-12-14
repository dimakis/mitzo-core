import { MitzoBrand } from '../components/shell';
import { describeRefusal } from '../data/refusals';
import { useSession } from '../data/store';
import { useKernelEvents } from '../data/use-kernel-events';
import type { KernelStatus } from '../data/gateway';

function kernelLine(k: KernelStatus | null): string {
  if (!k || k.state === 'connecting') return 'Connecting to the kernel…';
  if (k.state === 'connected') return 'Connected to the kernel.';
  return describeRefusal({ source: 'gateway', code: k.code }).text;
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
  const events = useKernelEvents('head');
  if (auth.state !== 'signed_in') return null;
  return (
    <main className="home-page">
      <header>
        <MitzoBrand />
        <button type="button" onClick={() => void signOut()}>
          Sign out
        </button>
      </header>
      <p className="home-status">
        Signed in as {auth.device} until {new Date(auth.expiresAt).toLocaleString()}.
        <br />
        {kernelLine(kernel)}
      </p>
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
