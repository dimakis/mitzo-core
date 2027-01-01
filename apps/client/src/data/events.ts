// The gateway's event stream: the kernel's events after a cursor, as
// server-sent events. The cursor is the only way to catch up: a reconnecting
// EventSource sends the last cursor it received (Last-Event-ID), and a new
// stream starts after the cursor the caller keeps. No acknowledgements, no
// snapshots and no polling.

import { accountsMayHaveChanged } from './accounts/signal';
import { parseUpdate, type OutboxUpdate } from './chat/outbox';
import type { KernelStatus, Refusal } from './gateway';

/** Every event type in the kernel's closed list (schemas/client/v1/event.schema.json). */
export const KNOWN_EVENT_TYPES = [
  'session.opening',
  'session.open',
  'session.stopping',
  'session.quiesced',
  'session.unavailable',
  'session.closed',
  'session.abandoned',
  'session.close_requested',
  'session.restart_requested',
  'session.mode_changed',
  'session.overrides_changed',
  'grant.revoked',
  'session.cleaned_up',
  'session.served',
  'turn.waiting',
  'turn.started',
  'turn.cancelling',
  'turn.ended',
  'turn.steer',
  'steer.written',
  'steer.taken',
  'steer.became_turn',
  'steer.discarded',
  'steer.not_delivered',
  'steer.delivery_unknown',
  'op.proposed',
  'op.awaiting_approval',
  'op.dispatching',
  'op.completed',
  'op.failed',
  'op.denied',
  'op.cancelled',
  'op.interrupted',
  'op.outcome_unknown',
  'op.unknown_acknowledged',
  'op.reconciled',
  'op.query_answer',
  'budget.count',
  'budget.refused',
  'relay.upstream_refused',
  'budget.day',
  'budget.cap',
  'budget.session',
  'relay.credential_issued',
  'session.recovery_released',
  'turn.content',
  'kernel.started',
  'kernel.self_test',
  'storage.threshold',
  'store.rotated',
  'adapter.protocol_violation',
  'provider.protocol_violation',
  'service.grant_all_started',
  'service.grant_all_ended',
] as const;

export type KnownEventType = (typeof KNOWN_EVENT_TYPES)[number];

const KNOWN = new Set<string>(KNOWN_EVENT_TYPES);

/**
 * One event from the kernel's log. `known` is false for a type this client
 * does not know (a newer kernel) or a message it cannot read: it is shown as
 * unknown and reported, never dropped and never a crash.
 */
export interface KernelEvent {
  cursor: string;
  type: string;
  known: boolean;
  session?: string;
  sessionRevision?: number;
  /** The event as the kernel logged it. */
  raw: unknown;
}

/** Reads one `kernel` server-sent event. Never throws. */
export function parseKernelEvent(id: string, data: string): KernelEvent {
  let raw: unknown;
  try {
    raw = JSON.parse(data);
  } catch {
    return { cursor: id, type: '(unreadable)', known: false, raw: data };
  }
  const o = typeof raw === 'object' && raw !== null ? (raw as Record<string, unknown>) : {};
  const type = typeof o.type === 'string' ? o.type : '(no type)';
  const cursor = typeof o.cursor === 'string' ? o.cursor : id;
  return {
    cursor,
    type,
    known: KNOWN.has(type),
    ...(typeof o.session === 'string' ? { session: o.session } : {}),
    ...(typeof o.session_revision === 'number' ? { sessionRevision: o.session_revision } : {}),
    raw,
  };
}

/** Why a stream ended for good. */
export type StreamEnd =
  /** This device's login ended (`login_expired` or `not_signed_in`). */
  | { kind: 'login'; code: string }
  /** The kernel refused the read (for example `cursor_ahead`). */
  | { kind: 'refused'; refusal: Refusal }
  /** The gateway refused the stream or closed it. */
  | { kind: 'closed' };

export interface StreamHandlers {
  onEvent(e: KernelEvent): void;
  onStatus(s: KernelStatus): void;
  onUnknown?(e: KernelEvent): void;
  /**
   * The stream connected: at its first opening and at every reconnection,
   * including one the EventSource makes by itself. The gateway's `outbox`
   * events carry no cursor, so a device lists the messages again here.
   */
  onConnect?(): void;
  /** A change to the owner's messages or holds (`outbox` events); `null` for one that could not be read. */
  onOutbox?(u: OutboxUpdate | null): void;
  onEnd(end: StreamEnd): void;
}

/** The parts of EventSource the stream uses, so tests can supply one. */
export interface EventSourceLike {
  readonly readyState: number;
  addEventListener(type: string, listener: (e: MessageEvent<string>) => void): void;
  onerror: ((e: Event) => void) | null;
  close(): void;
}

export type EventSourceFactory = (url: string) => EventSourceLike;

const CLOSED = 2;

/**
 * Opens one of the gateway's streams: `on` listens for its own events, and
 * the endings every stream has (the login's, a refusal, the gateway closing
 * it) come to `onEnd` once. Returns a function that closes it.
 */
export function openStream(
  url: string,
  on: Record<string, (m: MessageEvent<string>) => void>,
  onEnd: (end: StreamEnd) => void,
  factory: EventSourceFactory = (u) => new EventSource(u, { withCredentials: true }),
): () => void {
  const source = factory(url);
  let ended = false;
  const end = (e: StreamEnd) => {
    if (ended) return;
    ended = true;
    source.close();
    onEnd(e);
  };
  for (const [type, listener] of Object.entries(on)) {
    source.addEventListener(type, (m) => {
      if (!ended) listener(m);
    });
  }
  source.addEventListener('login', (m) => {
    let code = 'not_signed_in';
    try {
      const v = JSON.parse(m.data) as { code?: unknown };
      if (typeof v.code === 'string') code = v.code;
    } catch {
      // The stream still ended for the login; keep the default code.
    }
    end({ kind: 'login', code });
  });
  source.addEventListener('refused', (m) => {
    let code = 'invalid';
    let detail: string | undefined;
    try {
      const v = JSON.parse(m.data) as { code?: unknown; detail?: unknown };
      if (typeof v.code === 'string') code = v.code;
      if (typeof v.detail === 'string') detail = v.detail;
    } catch {
      // Unreadable refusal: shown as `invalid`.
    }
    end({ kind: 'refused', refusal: { source: 'read', code, ...(detail ? { detail } : {}) } });
  });
  // EventSource reconnects by itself (sending Last-Event-ID) unless the
  // gateway refused the stream; then it is closed and does not come back.
  source.onerror = () => {
    if (source.readyState === CLOSED) end({ kind: 'closed' });
  };
  return () => {
    ended = true;
    source.close();
  };
}

/**
 * Opens the stream after `after` (`start`, `head` or a cursor). Returns a
 * function that closes it. Closing it changes nothing at the kernel.
 */
export function openEventStream(
  after: string,
  handlers: StreamHandlers,
  factory?: EventSourceFactory,
  /** Only this session's events. */
  session?: string,
): () => void {
  const filter = session === undefined ? '' : `&session=${encodeURIComponent(session)}`;
  return openStream(
    `/api/events?after=${encodeURIComponent(after)}${filter}`,
    {
      kernel(m) {
        const e = parseKernelEvent(m.lastEventId, m.data);
        if (!e.known) {
          console.warn('[mitzo] unknown kernel event', { cursor: e.cursor, type: e.type });
          handlers.onUnknown?.(e);
        }
        handlers.onEvent(e);
      },
      open() {
        handlers.onConnect?.();
        if (session === undefined) accountsMayHaveChanged();
      },
      // Another device added an API key, or may have. It carries no more than that.
      accounts: accountsMayHaveChanged,
      outbox(m) {
        const u = parseUpdate(m.data);
        if (!u) {
          // Reported, and the handler lists the messages again rather than miss it.
          console.warn('[mitzo] unreadable outbox event', { stage: 'event_stream', code: 'unexpected_answer' });
        }
        handlers.onOutbox?.(u);
      },
      status(m) {
        try {
          handlers.onStatus(JSON.parse(m.data) as KernelStatus);
        } catch {
          console.warn('[mitzo] unreadable gateway status', { stage: 'event_stream' });
        }
      },
    },
    handlers.onEnd,
    factory,
  );
}
