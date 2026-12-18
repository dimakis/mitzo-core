// Kernel events in the wire's shape (schemas/client/v1/event.schema.json),
// for tests. Identifiers have the kernel's forms; they are made here, not
// copied from any real log.

import { parseKernelEvent, type EventSourceLike, type KernelEvent } from '../events';

export const TURN_1 = '1'.repeat(32);
export const TURN_2 = '2'.repeat(32);
export const STEER_1 = 'a'.repeat(32);
export const DIGEST = `sha256:${'0'.repeat(64)}`;

export interface Wire {
  cursor: string;
  epoch: number;
  at: number;
  session?: string;
  session_revision?: number;
  type: string;
  data: Record<string, unknown>;
}

/** Makes events with increasing cursors; session events carry a growing revision. */
export function script(session = '1', from = 0, fromRevision = 0) {
  let seq = from;
  let revision = fromRevision;
  return {
    /** A session event. */
    ev(type: string, data: Record<string, unknown> = {}, s = session): Wire {
      seq += 1;
      revision += 1;
      return {
        cursor: `c1.${seq}.0`,
        epoch: 1,
        at: 1_796_950_000_000 + seq * 1000,
        session: s,
        session_revision: revision,
        type,
        data,
      };
    },
    /** An installation event. */
    install(type: string, data: Record<string, unknown> = {}): Wire {
      seq += 1;
      return { cursor: `c1.${seq}.0`, epoch: 1, at: 1_796_950_000_000 + seq * 1000, type, data };
    },
  };
}

export function asEvent(w: Wire): KernelEvent {
  return parseKernelEvent(w.cursor, JSON.stringify(w));
}

export const opening = (mode = 'agent') => ({
  instance: 1,
  backend: 'claude',
  manifest_digest: DIGEST,
  launch_digest: DIGEST,
  mode,
  opened_by: 'owner',
  overrides: [],
  start_kind: 'fresh',
});

export const prompt = (turn: string, text: string, origin = 'owner') => ({
  turn,
  origin,
  input_digest: DIGEST,
  content: { prompt: text },
});

export const proposed = (op: string, turn: string, tool: string, args: unknown) => ({
  op,
  turn,
  instance: 1,
  tool_call_id: `call-${op}`,
  tool,
  kind: 'native',
  class: 'effectful',
  policy_revision: 1,
  arguments_digest: DIGEST,
  content: { arguments: args },
});

export const assistant = (turn: string, text: string) => ({
  turn,
  kind: 'assistant',
  content: { body: text },
});

/** A session that is open, with one running turn and one tool waiting for approval. */
export function waitingSession(s = script()) {
  return [
    s.ev('session.opening', opening()),
    s.ev('session.open', { instance: 1 }),
    s.ev('turn.started', prompt(TURN_1, 'List the files\nin the repo')),
    s.ev('turn.content', assistant(TURN_1, 'I will run **ls**.')),
    s.ev('op.proposed', proposed('g1.1', TURN_1, 'Bash', { command: 'ls -la' })),
    s.ev('op.awaiting_approval', {
      op: 'g1.1',
      approval: '1',
      expires_at: 1_797_000_000_000,
      shown: ['g1.1'],
    }),
  ];
}

/**
 * One session as the gateway's `/api/sessions` reads give it: the kernel's
 * `session_view` with the gateway's `name`, `name_source` and `last_input_at`.
 */
export function wireView(session: string, over: Record<string, unknown> = {}) {
  return {
    session,
    state: 'open',
    session_revision: 5,
    instance: 1,
    steer_pending: false,
    policy_revision: 1,
    mode: 'agent',
    budget: 100,
    spent: 3,
    powers: [],
    pending: {},
    outcome_unknown: false,
    awaiting_approval: false,
    name: `Chat ${session}`,
    name_source: 'number',
    ...over,
  };
}

/** An EventSource the test drives: what the gateway's `/api/events` would send. */
export class FakeSource implements EventSourceLike {
  static opened: FakeSource[] = [];
  readyState = 1;
  onerror: ((e: Event) => void) | null = null;
  url: string;
  listeners = new Map<string, (e: MessageEvent<string>) => void>();
  constructor(url: string) {
    this.url = url;
    FakeSource.opened.push(this);
  }
  static latest(): FakeSource {
    const s = FakeSource.opened.at(-1);
    if (!s) throw new Error('no stream was opened');
    return s;
  }
  addEventListener(type: string, l: (e: MessageEvent<string>) => void) {
    this.listeners.set(type, l);
  }
  close() {
    this.readyState = 2;
  }
  emit(type: string, data: string, lastEventId = '') {
    this.listeners.get(type)?.(new MessageEvent(type, { data, lastEventId }));
  }
  /** Sends kernel events, as the gateway's relay does. */
  send(...events: Wire[]) {
    for (const w of events) this.emit('kernel', JSON.stringify(w), w.cursor);
  }
  closeFromServer() {
    this.readyState = 2;
    this.onerror?.(new Event('error'));
  }
}
