// Accounts and usage (docs/app.md section 4.9; slice 24): the enrolled
// accounts, the day's count and cap, and each live chat's count, as the
// kernel's current-state reads give them. The counts are read, never worked
// out from events: the log carries a count only every few requests, so a
// count from the log would run behind the kernel's.
//
// Read while the screen is open, and again when the device's one event
// stream moves on or says that there may be a new account; nothing polls. One read at a time: a change that arrives
// during a read is read next.

import { create } from 'zustand';
import { useChat } from '../chat/store';
import { callGateway, type Refusal, type Result } from '../gateway';
import type { AccountView } from '../open/picker';
import { useSession } from '../store';
import { onAccountsChange } from './signal';

/** The day's model requests, and the cap if the owner has set one. */
export interface DayUsage {
  count: number;
  cap?: number;
}

/** One live chat's own count. */
export interface ChatUsage {
  session: string;
  name: string;
  spent: number;
  budget: number;
  /** The session's revision, which a command about it names. */
  revision: number;
}

/** One source: its last answer, and why the newest read of it failed. */
export interface Reading<T> {
  value: T | null;
  refusal: Refusal | null;
}

export interface AccountsState {
  accounts: Reading<AccountView[]>;
  day: Reading<DayUsage>;
  chats: Reading<ChatUsage[]>;
  /** Reads all three again. */
  load(): Promise<void>;
  /** Reads now and whenever the event stream moves on, until the function it returns is called. */
  follow(): () => void;
}

const unexpected: Refusal = { source: 'network', code: 'unexpected_answer' };

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

const ACCOUNT_STATES = new Set(['usable', 'expired', 'refused', 'not_enrolled']);
/** The states of an account whose saved file can't be used: only these may leave the kind out. */
const FILE_STATES = new Set(['unreadable', 'unknown']);

function parseAccount(v: unknown): AccountView | null {
  return isObject(v) &&
    typeof v.label === 'string' &&
    typeof v.state === 'string' &&
    (ACCOUNT_STATES.has(v.state)
      ? typeof v.kind === 'string'
      : FILE_STATES.has(v.state) &&
        typeof v.reason === 'string' &&
        (v.kind === undefined || typeof v.kind === 'string')) &&
    typeof v.renews === 'boolean' &&
    (v.reason === undefined || typeof v.reason === 'string') &&
    (v.expiry === undefined || typeof v.expiry === 'number') &&
    (v.added_at === undefined || typeof v.added_at === 'number') &&
    (v.added_by === undefined || v.added_by === 'mac' || v.added_by === 'client')
    ? (v as unknown as AccountView)
    : null;
}

function parseDay(v: unknown): DayUsage | null {
  if (!isObject(v) || typeof v.day_count !== 'number') return null;
  if (v.daily_cap === undefined) return { count: v.day_count };
  return typeof v.daily_cap === 'number' ? { count: v.day_count, cap: v.daily_cap } : null;
}

function parseChat(v: unknown): ChatUsage | null {
  return isObject(v) &&
    typeof v.session === 'string' &&
    typeof v.name === 'string' &&
    typeof v.spent === 'number' &&
    typeof v.budget === 'number' &&
    typeof v.session_revision === 'number'
    ? {
        session: v.session,
        name: v.name,
        spent: v.spent,
        budget: v.budget,
        revision: v.session_revision,
      }
    : null;
}

/** Every member read, or null: a list is never shown with a row missing. */
function listOf<T>(parse: (v: unknown) => T | null) {
  return (v: unknown): T[] | null => {
    if (!Array.isArray(v)) return null;
    const out: T[] = [];
    for (const row of v) {
      const read = parse(row);
      if (read === null) return null;
      out.push(read);
    }
    return out;
  };
}

/** The accounts, and whether the kernel asked its custodian for them just now. */
export interface AccountsNow {
  accounts: AccountView[];
  /** False when this is the kernel's last view: a key just saved may be missing from it. */
  refreshed: boolean;
}

/** Reads the accounts once, for a question the list on the screen can't settle. */
export async function readAccounts(): Promise<Result<AccountsNow>> {
  const r = await callGateway('/api/accounts', { method: 'GET' }, { read: true });
  const result = r.ok && isObject(r.value) ? r.value.result : undefined;
  const accounts = isObject(result) ? listOf(parseAccount)(result.accounts) : null;
  if (isObject(result) && accounts && typeof result.refreshed === 'boolean') {
    return { ok: true, value: { accounts, refreshed: result.refreshed } };
  }
  const refusal = r.ok ? unexpected : r.refusal;
  console.warn('[mitzo] accounts read failed', {
    stage: 'accounts_settle',
    source: refusal.source,
    code: refusal.code,
  });
  return { ok: false, refusal };
}

const EMPTY = {
  accounts: { value: null, refusal: null },
  day: { value: null, refusal: null },
  chats: { value: null, refusal: null },
};

export interface AccountsDeps {
  fetchImpl?: typeof fetch;
}

export function createAccountsStore(deps: AccountsDeps = {}) {
  /** One current-state read's member, or the refusal. */
  async function read<T>(
    path: string,
    member: string,
    parse: (v: unknown) => T | null,
  ): Promise<Result<T>> {
    const r = await callGateway(path, { method: 'GET' }, { fetchImpl: deps.fetchImpl, read: true });
    if (!r.ok) return r;
    const result = isObject(r.value) ? r.value.result : undefined;
    const value = isObject(result) ? parse(result[member]) : null;
    return value === null ? { ok: false, refusal: unexpected } : { ok: true, value };
  }

  return create<AccountsState>()((set, get) => {
    let inflight = false;
    let again = false;
    /** Moves on when the screen closes: nothing read before then is applied. */
    let generation = 0;

    /** `last` with `r` applied: a failed read keeps the last answer, and says why. */
    function applied<T>(source: string, last: Reading<T>, r: Result<T>): Reading<T> {
      if (r.ok) return { value: r.value, refusal: null };
      console.warn('[mitzo] accounts read failed', {
        stage: 'accounts_read',
        read: source,
        source: r.refusal.source,
        code: r.refusal.code,
      });
      if (
        r.refusal.source === 'gateway' &&
        (r.refusal.code === 'not_signed_in' || r.refusal.code === 'login_expired')
      ) {
        useSession.getState().loginEnded(r.refusal);
      }
      return { value: last.value, refusal: r.refusal };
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
            const [accounts, day, chats] = await Promise.all([
              read('/api/accounts', 'accounts', listOf(parseAccount)),
              read('/api/installation', 'installation', parseDay),
              read('/api/sessions?live_only=true', 'sessions', listOf(parseChat)),
            ]);
            if (mine !== generation) continue;
            const s = get();
            set({
              accounts: applied('accounts', s.accounts, accounts),
              day: applied('installation', s.day, day),
              chats: applied('sessions', s.chats, chats),
            });
          } while (again);
        } finally {
          inflight = false;
        }
      },

      follow() {
        void get().load();
        const off = useChat.subscribe((s, prev) => {
          if (s.cursor !== prev.cursor) void get().load();
        });
        const offAccounts = onAccountsChange(() => void get().load());
        return () => {
          off();
          offAccounts();
          generation += 1;
          again = false;
          set(EMPTY);
        };
      },
    };
  });
}

/** The app's accounts and usage. */
export const useAccounts = createAccountsStore();
