// The owner's devices (docs/app.md section 3.8; MVP 1 line 1.6): each
// device's login, removing one, and renewing this one with the passphrase.
// Read when the screen opens and after each change; nothing polls. The
// screen resets the store when it closes, so a list is never shown again to
// whoever opens the screen next, after a sign-out or not, until it has been
// read again.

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
  /** Reads the list. Only the newest read's answer is applied. */
  load(): Promise<void>;
  remove(id: number): Promise<boolean>;
  renew(passphrase: string): Promise<boolean>;
  /** Forgets everything: the screen has closed. Answers still on their way are dropped. */
  reset(): void;
}

const EMPTY = {
  list: null,
  readRefusal: null,
  removing: {},
  renewing: null,
  renewedUntil: null,
};

/** The gateway's answers that mean this device has no live login. */
const loginGone = (r: Refusal) =>
  r.source === 'gateway' && (r.code === 'not_signed_in' || r.code === 'login_expired');

export function createDevicesStore(gateway: Gateway = createGateway()) {
  return create<DevicesState>()((set, get) => {
    // A read's answer is applied only while it is still the newest read, so
    // a slow read can never bring back a list a later read replaced. A reset
    // starts a new generation: nothing begun before it is shown after it.
    let reads = 0;
    let generation = 0;
    const setRemoving = (id: number, p: Pending) =>
      set((s) => ({ removing: { ...s.removing, [id]: p } }));
    /** Reports a refusal; one that means the login has ended signs the device out. */
    const refused = (stage: string, r: Refusal) => {
      console.warn('[mitzo] devices request refused', {
        stage,
        source: r.source,
        code: r.code,
      });
      if (loginGone(r)) useSession.getState().loginEnded(r);
    };
    return {
      ...EMPTY,

      async load() {
        const mine = ++reads;
        const r = await gateway.devices();
        if (mine !== reads) return;
        if (r.ok) {
          set({ list: r.value, readRefusal: null });
          return;
        }
        refused('devices_read', r.refusal);
        set({ readRefusal: r.refusal });
      },

      async remove(id) {
        const mine = generation;
        setRemoving(id, { state: 'sending' });
        const r = await gateway.removeDevice(id);
        if (mine !== generation) {
          if (!r.ok) refused('device_remove', r.refusal);
          return r.ok;
        }
        if (!r.ok) {
          refused('device_remove', r.refusal);
          setRemoving(id, { state: 'refused', refusal: r.refusal });
          return false;
        }
        setRemoving(id, null);
        await get().load();
        return true;
      },

      async renew(passphrase) {
        const mine = generation;
        set({ renewing: { state: 'sending' } });
        const r = await gateway.renewLogin(passphrase);
        if (!r.ok) {
          refused('device_renew', r.refusal);
          if (mine === generation) set({ renewing: { state: 'refused', refusal: r.refusal } });
          return false;
        }
        // The login's new expiry holds whether or not the screen is still open.
        useSession.getState().loginRenewed(r.value.expiresAt);
        if (mine !== generation) return true;
        set({ renewing: null, renewedUntil: r.value.expiresAt });
        await get().load();
        return true;
      },

      reset() {
        reads += 1;
        generation += 1;
        set(EMPTY);
      },
    };
  });
}

/** The app's devices store. */
export const useDevices = createDevicesStore();
