// Push, through whatever native shell runs the client; nothing on the web.
//
// The shell registers with its push service (APNs on iOS) and the token goes
// to the gateway (`POST /api/push/device`) once for each login: after the
// token arrives and whenever the device signs in. With it go the digests of
// the shell's two secrets for answering an approval from its notification,
// which the shell's native code does (`ios/`). A tapped notification
// opens its `path`, a route on this page's own origin. Removing a
// notification the gateway withdraws is the shell's native code, because it
// must run while the app is in the background.
//
// This file knows nothing of Capacitor: it talks to `NativeBridge`.

import { createGateway, type Gateway } from '../data/gateway';
import { useSession, type SessionState } from '../data/store';
import type { NativeBridge } from './bridge';
import { nativeBridge } from './index';
import { clientRoute } from './route';

export interface PushDeps {
  bridge: Pick<NativeBridge, 'push'>;
  gateway: Pick<Gateway, 'registerPush'>;
  session: {
    getState(): Pick<SessionState, 'auth'>;
    subscribe(fn: (s: Pick<SessionState, 'auth'>) => void): () => void;
  };
  /** Opens a route of the client. */
  open(route: string): void;
  origin: string;
}

function defaults(): PushDeps {
  return {
    bridge: nativeBridge(),
    gateway: createGateway(),
    session: useSession,
    open: (route) => window.location.assign(route),
    origin: window.location.origin,
  };
}

/** Starts push in a native shell. Resolves once registration has been asked for. */
export async function startPush(deps: PushDeps = defaults()): Promise<void> {
  const push = deps.bridge.push;
  if (!push) return;
  let token: string | null = null;
  let registeredFor: string | null = null;
  let inFlight = false;
  let again = false;

  // Every registration replaces the last one's, so each carries them. Without
  // them notifications still come, and offer only Review.
  const answerDigests = () =>
    push.answerDigests().catch((e: unknown) => {
      const code = (e as { code?: unknown } | null)?.code;
      console.warn('[mitzo] no answers from notifications', { stage: 'push_secrets', code });
      return null;
    });

  async function registerIfSignedIn(): Promise<void> {
    if (inFlight) {
      // Looked at again when the one in flight ends: the login may have
      // changed meanwhile.
      again = true;
      return;
    }
    const auth = deps.session.getState().auth;
    if (!token || auth.state !== 'signed_in') return;
    const login = `${token}|${auth.device}|${auth.expiresAt}`;
    if (registeredFor === login) return;
    inFlight = true;
    try {
      const r = await deps.gateway.registerPush(token, await answerDigests());
      if (r.ok) {
        registeredFor = login;
      } else {
        console.warn('[mitzo] push registration refused', {
          stage: 'push_register',
          source: r.refusal.source,
          code: r.refusal.code,
        });
      }
    } finally {
      inFlight = false;
    }
    if (again) {
      again = false;
      await registerIfSignedIn();
    }
  }

  deps.session.subscribe(() => void registerIfSignedIn());
  await push.onToken((t) => {
    token = t;
    registeredFor = null;
    void registerIfSignedIn();
  });
  await push.onRegistrationError((error) => {
    console.warn('[mitzo] push service registration failed', { stage: 'push_service', error });
  });
  await push.onOpen((data) => {
    const route = clientRoute(data.path, deps.origin);
    if (route) deps.open(route);
    else console.warn('[mitzo] notification path refused', { stage: 'push_open' });
  });
  const permission = await push.requestPermission();
  if (permission !== 'granted') {
    console.info('[mitzo] notifications not allowed on this device', {
      stage: 'push_permission',
      permission,
    });
    return;
  }
  await push.register();
}
