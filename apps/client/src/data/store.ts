// The client's state for sign-in, separate from every component. Screens
// read it with `useSession` and call its actions; they never call the gateway
// themselves. The chat port adds its own controller beside this one.

import { create } from 'zustand';
import { createGateway, type Gateway, type KernelStatus, type Refusal } from './gateway';

export type Auth =
  /** Not yet asked. */
  | { state: 'checking' }
  /** No live login on this device. `reason` says why, when there is one. */
  | { state: 'signed_out'; reason?: Refusal }
  | { state: 'signed_in'; device: string; expiresAt: number };

export interface SessionState {
  auth: Auth;
  kernel: KernelStatus | null;
  /** The last refusal from a sign-in attempt, for the sign-in screen. */
  signInRefusal: Refusal | null;
  signingIn: boolean;
  /** Asks the gateway whether this device has a live login. */
  check(): Promise<void>;
  signIn(passphrase: string, device: string): Promise<boolean>;
  signOut(): Promise<void>;
  /** This device's login ended (for example, the event stream said so). */
  loginEnded(reason: Refusal): void;
  setKernel(status: KernelStatus): void;
}

export function createSessionStore(gateway: Gateway = createGateway()) {
  return create<SessionState>()((set) => ({
    auth: { state: 'checking' },
    kernel: null,
    signInRefusal: null,
    signingIn: false,

    async check() {
      const r = await gateway.me();
      if (r.ok) {
        set({
          auth: { state: 'signed_in', device: r.value.device, expiresAt: r.value.expiresAt },
          kernel: r.value.kernel,
        });
      } else if (r.refusal.source === 'gateway' || r.refusal.source === 'network') {
        set({ auth: { state: 'signed_out', reason: r.refusal } });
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
        auth: { state: 'signed_in', device: r.value.device, expiresAt: r.value.expiresAt },
      });
      return true;
    },

    async signOut() {
      // Signing out ends this device's login only; it stops no agent.
      await gateway.signOut();
      set({ auth: { state: 'signed_out' }, kernel: null });
    },

    loginEnded(reason) {
      set({ auth: { state: 'signed_out', reason }, kernel: null });
    },

    setKernel(status) {
      set({ kernel: status });
    },
  }));
}

/** The app's store. */
export const useSession = createSessionStore();
