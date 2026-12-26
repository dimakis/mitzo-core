// The client's state for sign-in, separate from every component. Screens
// read it with `useSession` and call its actions; they never call the gateway
// themselves. The chat port adds its own controller beside this one.

import { create } from 'zustand';
import { createGateway, type Gateway, type KernelStatus, type Refusal } from './gateway';

/** The gateway's answers that mean this device has no live login. */
const LOGIN_ENDED = new Set(['not_signed_in', 'login_expired']);

export type Auth =
  /** Not yet asked. */
  | { state: 'checking' }
  /** Could not ask: the gateway is unreachable or failed. Nothing is known. */
  | { state: 'unavailable'; reason: Refusal }
  /** No live login on this device. `reason` says why, when there is one. */
  | { state: 'signed_out'; reason?: Refusal }
  | { state: 'signed_in'; device: string; expiresAt: number };

export interface SessionState {
  auth: Auth;
  kernel: KernelStatus | null;
  /** The last refusal from a sign-in attempt, for the sign-in screen. */
  signInRefusal: Refusal | null;
  signingIn: boolean;
  /** Why the last sign-out did not happen; the device is still signed in. */
  signOutRefusal: Refusal | null;
  /**
   * Asks the gateway whether this device has a live login. Only the
   * gateway's own answer that there is none signs the device out; a failure
   * to ask keeps a known login, and otherwise says the gateway is unavailable.
   */
  check(): Promise<void>;
  signIn(passphrase: string, device: string): Promise<boolean>;
  /** Ends this device's login. `false`, with `signOutRefusal`, if it did not. */
  signOut(): Promise<boolean>;
  /** This device's login ended (for example, the event stream said so). */
  loginEnded(reason: Refusal): void;
  /** This device's login was renewed (the Devices screen) and now lasts until `expiresAt`. */
  loginRenewed(expiresAt: number): void;
  setKernel(status: KernelStatus): void;
}

export function createSessionStore(gateway: Gateway = createGateway()) {
  return create<SessionState>()((set, get) => ({
    auth: { state: 'checking' },
    kernel: null,
    signInRefusal: null,
    signingIn: false,
    signOutRefusal: null,

    async check() {
      const r = await gateway.me();
      if (r.ok) {
        set({
          auth: { state: 'signed_in', device: r.value.device, expiresAt: r.value.expiresAt },
          kernel: r.value.kernel,
        });
        return;
      }
      if (r.refusal.source === 'gateway' && LOGIN_ENDED.has(r.refusal.code)) {
        set({ auth: { state: 'signed_out', reason: r.refusal }, kernel: null });
        return;
      }
      // The gateway could not answer. A known login stays; otherwise say so.
      console.warn('[mitzo] login check failed', {
        stage: 'check',
        source: r.refusal.source,
        code: r.refusal.code,
      });
      if (get().auth.state !== 'signed_in') {
        set({ auth: { state: 'unavailable', reason: r.refusal } });
      }
    },

    async signIn(passphrase, device) {
      set({ signingIn: true, signInRefusal: null });
      const r = await gateway.signIn(passphrase, device);
      if (!r.ok) {
        set({ signingIn: false, signInRefusal: r.refusal });
        return false;
      }
      set({
        signingIn: false,
        signOutRefusal: null,
        auth: { state: 'signed_in', device: r.value.device, expiresAt: r.value.expiresAt },
      });
      return true;
    },

    async signOut() {
      // Signing out ends this device's login only; it stops no agent.
      const r = await gateway.signOut();
      // A login the gateway no longer has is signed out already.
      const gone = !r.ok && r.refusal.source === 'gateway' && LOGIN_ENDED.has(r.refusal.code);
      if (!r.ok && !gone) {
        set({ signOutRefusal: r.refusal });
        return false;
      }
      set({ auth: { state: 'signed_out' }, kernel: null, signOutRefusal: null });
      return true;
    },

    loginEnded(reason) {
      set({ auth: { state: 'signed_out', reason }, kernel: null });
    },

    loginRenewed(expiresAt) {
      const auth = get().auth;
      if (auth.state === 'signed_in') set({ auth: { ...auth, expiresAt } });
    },

    setKernel(status) {
      set({ kernel: status });
    },
  }));
}

/** The app's store. */
export const useSession = createSessionStore();
