// The gateway's record of every try to add an API key from a device
// (docs/harnesses.md section 5.8), and which of them this device has still
// to tell the owner of: each one made on another device that saved a key, or
// may have. The gateway keeps the record and what was seen; nothing of it is
// kept on the device.

import { create } from 'zustand';
import { callGateway, type Refusal } from '../gateway';
import { onAccountsChange } from './signal';

/** One try (apps/gateway `key_tries::Try`). Never the key. */
export interface KeyTry {
  id: number;
  /** Milliseconds since the Unix epoch. */
  at: number;
  device: string;
  /** Made on this device. */
  self: boolean;
  /** Absent when what was typed was not a name. */
  label?: string;
  kind?: string;
  answer: string;
  /** This device has still to tell the owner of it. */
  unseen: boolean;
}

export interface TriesState {
  /** Newest first; null until read. */
  tries: KeyTry[] | null;
  /** Why the newest read failed; the last answer stays. */
  refusal: Refusal | null;
  load(): Promise<void>;
  /** The owner has seen these here. They stay in the record. */
  seen(ids: number[]): Promise<void>;
  /** Reads now, whenever there may be more, and when the app comes back. */
  follow(): () => void;
}

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function parseTry(v: unknown): KeyTry | null {
  return isObject(v) &&
    typeof v.id === 'number' &&
    typeof v.at === 'number' &&
    typeof v.device === 'string' &&
    typeof v.this === 'boolean' &&
    (v.label === undefined || typeof v.label === 'string') &&
    (v.kind === undefined || typeof v.kind === 'string') &&
    typeof v.answer === 'string' &&
    typeof v.unseen === 'boolean'
    ? {
        id: v.id,
        at: v.at,
        device: v.device,
        self: v.this,
        ...(v.label === undefined ? {} : { label: v.label }),
        ...(v.kind === undefined ? {} : { kind: v.kind }),
        answer: v.answer,
        unseen: v.unseen,
      }
    : null;
}

/** Every try, or null: a record is never shown with a row missing. */
function parseTries(v: unknown): KeyTry[] | null {
  if (!isObject(v) || !Array.isArray(v.tries)) return null;
  const out = v.tries.map(parseTry);
  return out.every((t) => t !== null) ? out : null;
}

const EMPTY = { tries: null, refusal: null };

export const useKeyTries = create<TriesState>()((set, get) => {
  let inflight = false;
  let again = false;
  /** Moves on when nothing follows any more: a read from before is dropped. */
  let generation = 0;

  function failed(stage: string, refusal: Refusal) {
    console.warn('[mitzo] key record failed', { stage, source: refusal.source, code: refusal.code });
  }

  return {
    ...EMPTY,

    async load() {
      if (inflight) {
        again = true;
        return;
      }
      inflight = true;
      try {
        do {
          again = false;
          const mine = generation;
          const r = await callGateway('/api/accounts/key-tries', { method: 'GET' });
          if (mine !== generation) continue;
          const tries = r.ok ? parseTries(r.value) : null;
          if (tries) {
            set({ tries, refusal: null });
          } else {
            const refusal: Refusal = r.ok
              ? { source: 'network', code: 'unexpected_answer' }
              : r.refusal;
            failed('key_tries_read', refusal);
            set({ refusal });
          }
        } while (again);
      } finally {
        inflight = false;
      }
    },

    async seen(ids) {
      const r = await callGateway('/api/accounts/key-tries/seen', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ ids }),
      });
      if (!r.ok) {
        // It stays on the screen, and in what the device reads next.
        failed('key_tries_seen', r.refusal);
        return;
      }
      const seen = new Set(ids);
      const tries = get().tries;
      if (tries) set({ tries: tries.map((t) => (seen.has(t.id) ? { ...t, unseen: false } : t)) });
    },

    follow() {
      void get().load();
      const off = onAccountsChange(() => void get().load());
      const back = () => {
        if (document.visibilityState === 'visible') void get().load();
      };
      document.addEventListener('visibilitychange', back);
      return () => {
        off();
        document.removeEventListener('visibilitychange', back);
        generation += 1;
        again = false;
        set(EMPTY);
      };
    },
  };
});

/** What came of a try, for people. An answer from a newer gateway shows as it is. */
export function answerText(answer: string): string {
  const texts: Record<string, string> = {
    asked: 'Sent, with no answer. It may have been saved.',
    added: 'Added.',
    added_not_ready: 'Saved. It couldn’t be used yet.',
    invalid: 'Refused: not a valid name, kind or key.',
    forbidden: 'Refused: the kernel did not take the gateway as the owner.',
    label_in_use: 'Refused: the name was taken.',
    store_failed: 'Not saved: the Mac couldn’t store it.',
    store_unknown: 'It may have been saved.',
    not_sent: 'Not sent: the kernel couldn’t be reached.',
    no_answer: 'The answer was lost. It may have been saved.',
  };
  return Object.hasOwn(texts, answer) ? texts[answer] : `Answer: ${answer}.`;
}
