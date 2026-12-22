// The owner's devices (docs/app.md section 3.8; MVP 1 line 1.6): each
// device's login, removing one, and renewing this one with the passphrase.
// Read when the screen opens and after each change; nothing polls.

import { create } from 'zustand';
import { createGateway, type Device, type Gateway, type Refusal } from '../gateway';
import { useSession } from '../store';

export type Pending = { state: 'sending' } | { state: 'refused'; refusal: Refusal } | null;

export interface DevicesState {
  list: Device[] | null;
  /** Why the last read failed; the list shown, if any, is the one before. */
  readRefusal: Refusal | null;
  /** Removals by device ID. */
  removing: Record<number, Pending>;
  renewing: Pending;
  /** When this device's login lasts until, after a renewal on this screen. */
  renewedUntil: number | null;
  load(): Promise<void>;
  remove(id: number): Promise<boolean>;
  renew(passphrase: string): Promise<boolean>;
  /** Forgets a refusal once it has been seen. */
  dismissRemove(id: number): void;
}

const EMPTY = {
  list: null,
  readRefusal: null,
  removing: {},
  renewing: null,
  renewedUntil: null,
};

export function createDevicesStore(gateway: Gateway = createGateway()) {
  return create<DevicesState>()((set, get) => {
    const setRemoving = (id: number, p: Pending) =>
      set((s) => ({ removing: { ...s.removing, [id]: p } }));
    const loginGone = (r: Refusal) =>
      r.source === 'gateway' && (r.code === 'not_signed_in' || r.code === 'login_expired');
    return {
      ...EMPTY,

      async load() {
        const r = await gateway.devices();
        if (r.ok) {
          set({ list: r.value, readRefusal: null });
          return;
        }
        console.warn('[mitzo] devices read failed', {
          stage: 'devices_read',
          source: r.refusal.source,
          code: r.refusal.code,
        });
        if (loginGone(r.refusal)) useSession.getState().loginEnded(r.refusal);
        set({ readRefusal: r.refusal });
      },

      async remove(id) {
        setRemoving(id, { state: 'sending' });
        const r = await gateway.removeDevice(id);
        if (!r.ok) {
          setRemoving(id, { state: 'refused', refusal: r.refusal });
          return false;
        }
        setRemoving(id, null);
        await get().load();
        return true;
      },

      async renew(passphrase) {
        set({ renewing: { state: 'sending' } });
        const r = await gateway.renewLogin(passphrase);
        if (!r.ok) {
          set({ renewing: { state: 'refused', refusal: r.refusal } });
          if (loginGone(r.refusal)) useSession.getState().loginEnded(r.refusal);
          return false;
        }
        set({ renewing: null, renewedUntil: r.value.expiresAt });
        useSession.getState().loginRenewed(r.value.expiresAt);
        await get().load();
        return true;
      },

      dismissRemove(id) {
        setRemoving(id, null);
      },
    };
  });
}

/** The app's devices store. */
export const useDevices = createDevicesStore();

/** For tests: the store as it starts. */
export const DEVICES_RESET = EMPTY;
