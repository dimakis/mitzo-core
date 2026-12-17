import type { CapacitorConfig } from '@capacitor/cli';

// The phone app: this client, in Capacitor's native shell (docs/app.md 4.10,
// decision 3). The shell loads the client from the gateway, so the phone
// always runs what the gateway serves; `dist/` is only Capacitor's fallback.
//
// `npx cap sync ios` reads two values from the environment, so neither the
// owner's tailnet name nor his bundle ID is committed:
//   MITZO_GATEWAY_URL  https://<mac>.<tailnet>.ts.net:8643
//   MITZO_BUNDLE_ID    the App ID registered for the shell (default below)
const gateway = process.env.MITZO_GATEWAY_URL;

const config: CapacitorConfig = {
  appId: process.env.MITZO_BUNDLE_ID ?? 'dev.mitzo.core',
  appName: 'Mitzo Core',
  webDir: 'dist',
  ios: {
    contentInset: 'never',
  },
  plugins: {
    PushNotifications: { presentationOptions: ['banner', 'list', 'sound', 'badge'] },
  },
  ...(gateway ? { server: { url: gateway, cleartext: false } } : {}),
};

export default config;
