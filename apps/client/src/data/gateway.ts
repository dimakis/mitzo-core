// The gateway's HTTP interface (apps/gateway, `http` module). Plain requests
// up; the event stream is in `events.ts`. No React here: screens use the
// store, and the store uses this.

import {
  parseHold,
  parseListing,
  parseMessage,
  type Hold,
  type OutboxMessage,
  type StopCommandParams,
} from './chat/outbox';

/** The gateway's own refusal codes. The list is closed (`GatewayCode` in apps/gateway). */
export const GATEWAY_CODES = [
  'not_signed_in',
  'login_expired',
  'bad_request',
  'forbidden_origin',
  'sign_in_refused',
  'sign_in_throttled',
  'store_unavailable',
  'kernel_unreachable',
  'kernel_credential_refused',
  'kernel_wrong_role',
  'kernel_protocol',
  'outcome_unknown',
  'work_items_unavailable',
  'id_reused',
  'unknown_message',
  'not_waiting',
  'unknown_repository',
  'working_copy_failed',
  'index_behind',
  'knowledge_unavailable',
  'instructions_too_long',
  'instructions_failed',
  'unknown_instructions',
  'invalid_profile',
  'unknown_profile',
  'profile_exists',
  'profile_changed',
  'unknown_account',
  'unknown_model',
] as const;

export type GatewayCode = (typeof GATEWAY_CODES)[number];

/** Why a request did not succeed. */
export type Refusal =
  /** The gateway refused, or could not forward. */
  | {
      source: 'gateway';
      code: string;
      /** Why there is no knowledge, by a code of its own (`knowledge_unavailable`). */
      why?: string;
    }
  /** The kernel refused a command, in its own shape. Nothing was written. */
  | { source: 'command'; code: string; detail?: string }
  /** The kernel refused a read. */
  | { source: 'read'; code: string; detail?: string }
  /** The work-item service refused (`work/service.ts`). Nothing was written. */
  | { source: 'work'; code: string; detail?: string }
  /** The gateway could not be reached, or answered something unexpected. */
  | { source: 'network'; code: 'unreachable' | 'unexpected_answer' }
  /** This device's own check failed (`open/instructions.ts`). */
  | { source: 'device'; code: 'digest_mismatch' | 'digest_unchecked' | 'opening_not_kept' };

export type Result<T> = { ok: true; value: T } | { ok: false; refusal: Refusal };

/** The gateway's connection to the kernel. */
export type KernelStatus =
  | { state: 'connecting' }
  | { state: 'connected'; owner: string; generation: number }
  | { state: 'unreachable'; code: string };

/** This device's login. */
export interface Me {
  device: string;
  /** Milliseconds since the Unix epoch. */
  expiresAt: number;
  kernel: KernelStatus;
}

export interface SignedIn {
  device: string;
  expiresAt: number;
}

/** One device's login (apps/gateway `GET /api/devices`). */
export interface Device {
  id: number;
  device: string;
  /** When its login expires or expired, in milliseconds since the Unix epoch. */
  expiresAt: number;
  state: 'live' | 'expired';
  /** Registered for push. */
  push: boolean;
  /** The device asking. */
  self: boolean;
}

/** The gateway's list of devices, checked member by member, or null if it does not fit. */
export function parseDevices(v: unknown): Device[] | null {
  if (!isObject(v) || !Array.isArray(v.devices)) return null;
  const out: Device[] = [];
  for (const d of v.devices) {
    if (
      !isObject(d) ||
      typeof d.id !== 'number' ||
      typeof d.device !== 'string' ||
      typeof d.expires_at !== 'number' ||
      (d.state !== 'live' && d.state !== 'expired') ||
      typeof d.push !== 'boolean' ||
      typeof d.this !== 'boolean'
    ) {
      return null;
    }
    out.push({
      id: d.id,
      device: d.device,
      expiresAt: d.expires_at,
      state: d.state,
      push: d.push,
      self: d.this,
    });
  }
  return out;
}

type Fetch = typeof fetch;

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

/** The refusal an error body carries, if it is one of the gateway's shapes. */
function refusalOf(body: unknown): Refusal | null {
  if (!isObject(body)) return null;
  const g = body.gateway;
  if (isObject(g) && typeof g.code === 'string') {
    return {
      source: 'gateway',
      code: g.code,
      ...(typeof g.why === 'string' ? { why: g.why } : {}),
    };
  }
  const r = body.refused;
  if (isObject(r) && typeof r.code === 'string') {
    return {
      source: 'command',
      code: r.code,
      ...(typeof r.detail === 'string' ? { detail: r.detail } : {}),
    };
  }
  return null;
}

/**
 * Where one turn begins in a session's log: `at` is its first event, and a
 * read of the session's events after `after` begins exactly there.
 */
export interface TurnStart {
  at: string;
  after: string;
}

/** A turn start from the gateway, or null if it is not one. */
function parseTurnStart(v: unknown): TurnStart | null {
  return isObject(v) && typeof v.at === 'string' && typeof v.after === 'string'
    ? { at: v.at, after: v.after }
    : null;
}

/** A current-state read: its answer as of `cursor`, to follow the events after. */
export interface StateRead<T> {
  cursor: string;
  value: T;
}

export interface Gateway {
  signIn(passphrase: string, device: string): Promise<Result<SignedIn>>;
  signOut(): Promise<Result<null>>;
  me(): Promise<Result<Me>>;
  /** Sends a command envelope as made. Retry with the same envelope (same command ID). */
  command(envelope: unknown): Promise<Result<unknown>>;
  /** `GET /api/sessions`: every session's view, each still to be checked by its reader. */
  sessions(): Promise<Result<StateRead<unknown[]>>>;
  /** `GET /api/sessions/{id}`: one session's view. */
  session(id: string): Promise<Result<StateRead<unknown>>>;
  /**
   * `GET /api/sessions/{id}/turns`: where the session's turns start, oldest
   * first, from the gateway's index (docs/app.md sections 3.3 and 4.5).
   */
  turns(id: string): Promise<Result<StateRead<TurnStart[]>>>;
  /** Registers this device's APNs token for push (the phone app only). */
  registerPush(token: string): Promise<Result<null>>;
  /** `GET /api/devices`: every device's login, live or expired, oldest first. */
  devices(): Promise<Result<Device[]>>;
  /** `POST /api/devices/remove`: ends that device's login and push. Safe to send again. */
  removeDevice(id: number): Promise<Result<null>>;
  /** `POST /api/devices/renew`: this device's login, renewed with the passphrase; its new expiry. */
  renewLogin(passphrase: string): Promise<Result<SignedIn>>;
  /**
   * The Needs-you list (`GET /api/needs-you`). With `after`, the gateway
   * answers once its index has read past that kernel cursor.
   */
  needsYou(after?: string): Promise<Result<NeedsYouView>>;
  /**
   * `POST /api/messages`: the owner's message, under this device's ID for it.
   * The same ID again changes nothing. The gateway sends it as a turn or a
   * steer when the session can take it.
   */
  postMessage(id: string, session: string, text: string): Promise<Result<OutboxMessage>>;
  /** `GET /api/messages`: every message not finished, and every hold. */
  messages(): Promise<Result<{ messages: OutboxMessage[]; holds: Hold[] }>>;
  /** `POST /api/messages/ID/take-back`: a message certainly not handed over. */
  takeBack(id: string): Promise<Result<OutboxMessage>>;
  /** `POST /api/messages/ID/send`: sends a message kept back by a stop, or refused. */
  sendMessage(id: string): Promise<Result<OutboxMessage>>;
  /** `POST /api/stop`: one recorded stop, the hold and then its commands. The same ID again completes it. */
  stop(id: string, session: string, commands: StopCommandParams[]): Promise<Result<Hold>>;
  /** `POST /api/holds/ID/lift`. */
  liftHold(session: string): Promise<Result<null>>;
  /**
   * Dismisses a finished item ("Not needed"; `POST /api/needs-you/dismiss`).
   * The gateway keeps it out of every device's list. Safe to send again.
   */
  dismissNeedsYou(id: string): Promise<Result<null>>;
}

/** One source of the Needs-you list, as of its own cursor. */
export interface NeedsYouSource {
  source: string;
  cursor: string;
  health: 'ok' | 'couldnt_check';
  code?: string;
}

/** One way to resolve an item. */
export type Resolve =
  /** A kernel command's body (`method` and members), less the members in `needs`. */
  | { by: 'command'; command: { method: string } & Record<string, unknown>; needs?: string[] }
  /** Something the application does: `ask_again`, `not_needed`. */
  | { by: 'application'; action: string }
  /** Nothing the owner can command: wait, or act outside the kernel. */
  | { by: 'outside'; action: string; until?: number };

/** One item waiting on the owner (apps/gateway `needs_you::Item`). */
export interface NeedsYouItem {
  id: string;
  kind: string;
  group: 'blocking' | 'decision';
  reason: string;
  /** Milliseconds since the Unix epoch, by the kernel's clock. */
  since: number;
  cursor: string;
  session?: string;
  session_revision?: number;
  mode?: string;
  detail: Record<string, unknown>;
  resolve: Resolve[];
}

export interface NeedsYouView {
  sources: NeedsYouSource[];
  items: NeedsYouItem[];
}

const optional = (v: unknown, type: 'string' | 'number') => v === undefined || typeof v === type;

function isResolve(r: unknown): r is Resolve {
  if (!isObject(r)) return false;
  switch (r.by) {
    case 'command':
      return (
        isObject(r.command) &&
        typeof r.command.method === 'string' &&
        (r.needs === undefined ||
          (Array.isArray(r.needs) && r.needs.every((n) => typeof n === 'string')))
      );
    case 'application':
      return typeof r.action === 'string';
    case 'outside':
      return typeof r.action === 'string' && optional(r.until, 'number');
    default:
      return false;
  }
}

function isSource(s: unknown): s is NeedsYouSource {
  return (
    isObject(s) &&
    typeof s.source === 'string' &&
    typeof s.cursor === 'string' &&
    (s.health === 'ok' || s.health === 'couldnt_check') &&
    optional(s.code, 'string')
  );
}

/**
 * The gateway's list, checked member by member for everything a screen reads
 * (an item's `detail` defaults to empty when absent), or null: an answer that
 * does not fit is refused as `unexpected_answer`, never rendered.
 */
export function parseNeedsYouView(v: unknown): NeedsYouView | null {
  if (!isObject(v) || !Array.isArray(v.sources) || !Array.isArray(v.items)) return null;
  if (!v.sources.every(isSource)) return null;
  const items: NeedsYouItem[] = [];
  for (const i of v.items) {
    if (
      !isObject(i) ||
      typeof i.id !== 'string' ||
      typeof i.kind !== 'string' ||
      (i.group !== 'blocking' && i.group !== 'decision') ||
      typeof i.reason !== 'string' ||
      typeof i.since !== 'number' ||
      typeof i.cursor !== 'string' ||
      !optional(i.session, 'string') ||
      !optional(i.session_revision, 'number') ||
      !optional(i.mode, 'string') ||
      (i.detail !== undefined && !isObject(i.detail)) ||
      !Array.isArray(i.resolve) ||
      !i.resolve.every(isResolve)
    ) {
      return null;
    }
    items.push({ ...(i as unknown as NeedsYouItem), detail: isObject(i.detail) ? i.detail : {} });
  }
  return { sources: v.sources, items };
}

/**
 * One request to the gateway: its body on success, otherwise the refusal it
 * carries. A kernel refusal (`{"refused": …}`) is a command's unless `read`
 * says the route is one of the kernel's reads.
 */
export async function callGateway(
  path: string,
  init: RequestInit,
  { fetchImpl = (...a) => fetch(...a), base = '', read = false }: { fetchImpl?: Fetch; base?: string; read?: boolean } = {},
): Promise<Result<unknown>> {
  let res: Response;
  try {
    res = await fetchImpl(base + path, { credentials: 'same-origin', ...init });
  } catch {
    return { ok: false, refusal: { source: 'network', code: 'unreachable' } };
  }
  let body: unknown = null;
  try {
    body = await res.json();
  } catch {
    body = null;
  }
  if (res.ok) return { ok: true, value: body };
  const refusal = refusalOf(body) ?? { source: 'network', code: 'unexpected_answer' };
  return {
    ok: false,
    refusal: read && refusal.source === 'command' ? { ...refusal, source: 'read' } : refusal,
  };
}

/** The gateway on this page's origin. `base` is for tests. */
export function createGateway(fetchImpl: Fetch = (...a) => fetch(...a), base = ''): Gateway {
  const call = (path: string, init: RequestInit) => callGateway(path, init, { fetchImpl, base });

  /** A current-state read: `{"result": {cursor, <member>}}`. */
  async function stateRead(path: string, member: string): Promise<Result<StateRead<unknown>>> {
    const r = await callGateway(path, { method: 'GET' }, { fetchImpl, base, read: true });
    if (!r.ok) return r;
    const result = isObject(r.value) ? r.value.result : undefined;
    if (!isObject(result) || typeof result.cursor !== 'string' || !(member in result)) {
      return { ok: false, refusal: { source: 'network', code: 'unexpected_answer' } };
    }
    return { ok: true, value: { cursor: result.cursor, value: result[member] } };
  }

  function post(path: string, payload?: unknown): Promise<Result<unknown>> {
    return call(path, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload ?? {}),
    });
  }

  return {
    async signIn(passphrase, device) {
      const r = await post('/api/sign-in', { passphrase, device });
      if (!r.ok) return r;
      const v = r.value;
      if (!isObject(v) || typeof v.device !== 'string' || typeof v.expires_at !== 'number') {
        return { ok: false, refusal: { source: 'network', code: 'unexpected_answer' } };
      }
      return { ok: true, value: { device: v.device, expiresAt: v.expires_at } };
    },
    async signOut() {
      const r = await post('/api/sign-out');
      return r.ok ? { ok: true, value: null } : r;
    },
    async me() {
      const r = await call('/api/me', { method: 'GET' });
      if (!r.ok) return r;
      const v = r.value;
      if (
        !isObject(v) ||
        typeof v.device !== 'string' ||
        typeof v.expires_at !== 'number' ||
        !isObject(v.kernel)
      ) {
        return { ok: false, refusal: { source: 'network', code: 'unexpected_answer' } };
      }
      return {
        ok: true,
        value: {
          device: v.device,
          expiresAt: v.expires_at,
          kernel: v.kernel as KernelStatus,
        },
      };
    },
    async command(envelope) {
      const r = await post('/api/command', envelope);
      if (!r.ok) return r;
      return isObject(r.value) && 'result' in r.value
        ? { ok: true, value: r.value.result }
        : { ok: false, refusal: { source: 'network', code: 'unexpected_answer' } };
    },
    async sessions() {
      const r = await stateRead('/api/sessions', 'sessions');
      if (!r.ok) return r;
      return Array.isArray(r.value.value)
        ? { ok: true, value: { cursor: r.value.cursor, value: r.value.value } }
        : { ok: false, refusal: { source: 'network', code: 'unexpected_answer' } };
    },
    async session(id) {
      return stateRead(`/api/sessions/${encodeURIComponent(id)}`, 'session');
    },
    async turns(id) {
      const r = await call(`/api/sessions/${encodeURIComponent(id)}/turns`, { method: 'GET' });
      if (!r.ok) return r;
      const v = r.value;
      const turns = isObject(v) && Array.isArray(v.turns) ? v.turns.map(parseTurnStart) : null;
      if (!isObject(v) || typeof v.cursor !== 'string' || !turns || turns.some((t) => t === null)) {
        return { ok: false, refusal: { source: 'network', code: 'unexpected_answer' } };
      }
      return { ok: true, value: { cursor: v.cursor, value: turns as TurnStart[] } };
    },
    async registerPush(token) {
      const r = await post('/api/push/device', { token });
      return r.ok ? { ok: true, value: null } : r;
    },
    async devices() {
      const r = await call('/api/devices', { method: 'GET' });
      if (!r.ok) return r;
      const devices = parseDevices(r.value);
      return devices ? { ok: true, value: devices } : UNEXPECTED;
    },
    async removeDevice(id) {
      const r = await post('/api/devices/remove', { id });
      return r.ok ? { ok: true, value: null } : r;
    },
    async renewLogin(passphrase) {
      const r = await post('/api/devices/renew', { passphrase });
      if (!r.ok) return r;
      const v = r.value;
      if (!isObject(v) || typeof v.device !== 'string' || typeof v.expires_at !== 'number') {
        return UNEXPECTED;
      }
      return { ok: true, value: { device: v.device, expiresAt: v.expires_at } };
    },
    async needsYou(after) {
      const q = after && after !== 'start' ? `?after=${encodeURIComponent(after)}` : '';
      const r = await call(`/api/needs-you${q}`, { method: 'GET' });
      if (!r.ok) return r;
      const view = parseNeedsYouView(isObject(r.value) ? r.value.needs_you : undefined);
      return view
        ? { ok: true, value: view }
        : { ok: false, refusal: { source: 'network', code: 'unexpected_answer' } };
    },
    async postMessage(id, session, text) {
      return member(await post('/api/messages', { id, session, text }), 'message', parseMessage);
    },
    async messages() {
      const r = await call('/api/messages', { method: 'GET' });
      if (!r.ok) return r;
      const listing = parseListing(r.value);
      return listing ? { ok: true, value: listing } : UNEXPECTED;
    },
    async takeBack(id) {
      const r = await post(`/api/messages/${encodeURIComponent(id)}/take-back`);
      return member(r, 'message', parseMessage);
    },
    async sendMessage(id) {
      return member(await post(`/api/messages/${encodeURIComponent(id)}/send`), 'message', parseMessage);
    },
    async stop(id, session, commands) {
      return member(await post('/api/stop', { id, session, commands }), 'hold', parseHold);
    },
    async liftHold(session) {
      const r = await post(`/api/holds/${encodeURIComponent(session)}/lift`);
      return r.ok ? { ok: true, value: null } : r;
    },
    async dismissNeedsYou(id) {
      const r = await post('/api/needs-you/dismiss', { id });
      return r.ok ? { ok: true, value: null } : r;
    },
  };
}

const UNEXPECTED = { ok: false, refusal: { source: 'network', code: 'unexpected_answer' } } as const;

/** `{"<key>": …}`, read by `parse`; an answer that does not fit is `unexpected_answer`. */
function member<T>(r: Result<unknown>, key: string, parse: (v: unknown) => T | null): Result<T> {
  if (!r.ok) return r;
  const v = isObject(r.value) ? parse(r.value[key]) : null;
  return v === null ? UNEXPECTED : { ok: true, value: v };
}
