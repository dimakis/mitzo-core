import type { CapacitorConfig } from '@capacitor/cli';

// The phone app: this client, in Capacitor's native shell (docs/app.md 4.10,
// decision 3). The shell loads the client from the gateway, so the phone
// always runs what the gateway serves; `dist/` is only Capacitor's fallback.
//
// Every `npx cap` command reads two values from the environment, so neither
// the owner's tailnet name nor his bundle ID is committed:
//   MITZO_GATEWAY_URL  required: https://<mac>.<tailnet>.ts.net:8643
//   MITZO_BUNDLE_ID    the App ID registered for the app (default below)
//
// Without the gateway's URL the app would load the bundled fallback, where
// every request and the push registration fail with nothing saying why, so
// a missing or non-https URL stops the command here instead.

/** The gateway's URL from the environment, or an error saying what is wrong. */
export function gatewayUrl(value: string | undefined): string {
  if (!value) {
    throw new Error(
      'MITZO_GATEWAY_URL is not set. Set it to the gateway, for example ' +
        'MITZO_GATEWAY_URL=https://<mac>.<tailnet>.ts.net:8643 npx cap sync ios ' +
        '(apps/client/README.md, "Installing it").',
    );
  }
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    throw new Error(`MITZO_GATEWAY_URL is not a URL: ${value}`);
  }
  if (url.protocol !== 'https:') {
    throw new Error(`MITZO_GATEWAY_URL must be https://, not ${url.protocol}//: ${value}`);
  }
  if (url.pathname !== '/' || url.search || url.hash) {
    throw new Error(`MITZO_GATEWAY_URL is the gateway's origin only, with no path: ${value}`);
  }
  return url.origin;
}

/** The bundle ID from the environment; unset or empty gives the default. */
export function bundleId(value: string | undefined): string {
  if (!value) return 'dev.mitzo.core';
  if (!/^[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+$/.test(value)) {
    throw new Error(`MITZO_BUNDLE_ID is not a bundle ID such as dev.mitzo.core: ${value}`);
  }
  return value;
}

const config: CapacitorConfig = {
  appId: bundleId(process.env.MITZO_BUNDLE_ID),
  appName: 'Mitzo Core',
  webDir: 'dist',
  ios: {
    contentInset: 'never',
  },
  plugins: {
    // The web view gets shorter as the keyboard opens, so the top of the page
    // stays on the screen. No client code calls the plugin.
    Keyboard: { resize: 'native' },
    PushNotifications: { presentationOptions: ['banner', 'list', 'sound', 'badge'] },
  },
  server: { url: gatewayUrl(process.env.MITZO_GATEWAY_URL), cleartext: false },
};

export default config;
