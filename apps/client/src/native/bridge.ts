// The one seam between the client and a native shell. Everything the client
// needs from a phone or desktop wrapper goes through `NativeBridge`; nothing
// else in the client imports a wrapper's packages. Today there are two
// adapters, chosen once at startup (`./index`):
//
// - `./web`: the browser. Everything is a no-op or absent.
// - `./capacitor`: the iOS app (Capacitor). The only file that may import
//   `@capacitor/*`; `bridge-imports.test.ts` enforces it.
//
// Another shell (Tauri, say) is one new adapter here plus its native project.
//
// Planned, not yet in the interface: secure storage, haptics, share. Each is
// added here first, with a web fallback, before a component uses it.

/** Where the client runs. */
export type Platform = 'web' | 'ios' | 'android' | 'desktop';

/** The data a tapped notification carries (the gateway's notice: `key`, `path`). */
export type NotificationData = Record<string, unknown>;

/**
 * The SHA-256, in hexadecimal, of the shell's two secrets for answering an
 * approval from its notification (docs/app.md section 4.3). The secrets stay
 * in native code.
 */
export interface AnswerDigests {
  reads: string;
  answers: string;
}

/** Push through the shell: the APNs (or other) token, and taps. */
export interface NativePush {
  /**
   * What lets this phone answer from a notification, registered with its
   * token; null in a shell that cannot. Rejects if its secrets cannot be had.
   */
  answerDigests(): Promise<AnswerDigests | null>;
  /** Asks the owner for permission; `granted` if notifications may show. */
  requestPermission(): Promise<'granted' | 'denied' | 'prompt'>;
  /** Registers with the push service; the token arrives through `onToken`. */
  register(): Promise<void>;
  /** Each `on…` resolves once the listener is attached. */
  onToken(fn: (token: string) => void): Promise<void>;
  onRegistrationError(fn: (error: string) => void): Promise<void>;
  /** A notification the owner tapped, with its data. */
  onOpen(fn: (data: NotificationData) => void): Promise<void>;
}

export interface NativeBridge {
  readonly platform: Platform;
  /** True inside a native shell. */
  readonly isNative: boolean;
  /** The shell's version (for example `0.1 (3)`), or null on the web. */
  appVersion(): Promise<string | null>;
  /** Push, or null where the shell has none (the web). */
  readonly push: NativePush | null;
}
