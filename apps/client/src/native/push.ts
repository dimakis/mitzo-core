// Push in the phone app (Capacitor); nothing on the web.
//
// The app registers with APNs through the Capacitor push plugin and hands the
// device token to the gateway (`POST /api/push/device`) once for each login:
// after the token arrives and whenever the device signs in. A tapped
// notification opens its `path`, a route on this page's own origin. Removing
// a notification the gateway withdraws is native code (the app delegate),
// because it must run while the app is in the background.

import { Capacitor } from '@capacitor/core';
import { PushNotifications } from '@capacitor/push-notifications';
import { createGateway, type Gateway } from '../data/gateway';
import { useSession, type SessionState } from '../data/store';
import { clientRoute } from './route';

/** The plugin calls this uses. */
export interface PushPlugin {
  requestPermissions(): Promise<{ receive: string }>;
  register(): Promise<void>;
  addListener(event: 'registration', fn: (t: { value: string }) => void): Promise<unknown>;
  addListener(event: 'registrationError', fn: (e: { error: string }) => void): Promise<unknown>;
  addListener(
    event: 'pushNotificationActionPerformed',
    fn: (a: { notification: { data?: Record<string, unknown> } }) => void,
  ): Promise<unknown>;
}

export interface PushDeps {
  native: boolean;
  plugin: PushPlugin;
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
    native: Capacitor.isNativePlatform(),
    plugin: PushNotifications as unknown as PushPlugin,
    gateway: createGateway(),
    session: useSession,
    open: (route) => window.location.assign(route),
    origin: window.location.origin,
  };
}

/** Starts push in the phone app. Resolves once registration has been asked for. */
export async function startPush(deps: PushDeps = defaults()): Promise<void> {
  if (!deps.native) return;
  let token: string | null = null;
  let registeredFor: string | null = null;
  let inFlight = false;
  let again = false;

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
      const r = await deps.gateway.registerPush(token);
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
  await deps.plugin.addListener('registration', (t) => {
    token = t.value;
    registeredFor = null;
    void registerIfSignedIn();
  });
  await deps.plugin.addListener('registrationError', (e) => {
    console.warn('[mitzo] APNs registration failed', { stage: 'apns_register', error: e.error });
  });
  await deps.plugin.addListener('pushNotificationActionPerformed', (a) => {
    const route = clientRoute(a.notification.data?.path, deps.origin);
    if (route) deps.open(route);
    else console.warn('[mitzo] notification path refused', { stage: 'push_open' });
  });
  const permission = await deps.plugin.requestPermissions();
  if (permission.receive !== 'granted') {
    console.info('[mitzo] notifications not allowed on this device', {
      stage: 'push_permission',
      receive: permission.receive,
    });
    return;
  }
  await deps.plugin.register();
}
