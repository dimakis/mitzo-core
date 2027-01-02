// Kernel events in the wire's shape (schemas/client/v1/event.schema.json),
// for tests. Identifiers have the kernel's forms; they are made here, not
// copied from any real log.

import { parseKernelEvent, type EventSourceLike, type KernelEvent } from '../events';
import { createGateway, type Gateway } from '../gateway';
import { EMPTY_OUTBOX } from './outbox';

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
  /** The command the gateway made for the owner (`gw.<id>.<n>`), on input and steer events. */
  command_id?: string;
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

/** A push to one branch, held by the session's relay while no turn runs. */
export const proposedPush = (op: string) => ({
  op,
  instance: 1,
  tool: 'R-push',
  kind: 'relay',
  class: 'effectful',
  policy_revision: 1,
  arguments_digest: DIGEST,
  binding_digest: DIGEST,
  content: {
    arguments: { body: null, title: null },
    write: {
      repository: { id: 101, owner: 'octo', name: 'app' },
      body_bytes: 512,
      request: {
        push: { commands: [{ ref: 'refs/heads/a', old: '1'.repeat(40), new: '2'.repeat(40) }] },
      },
    },
  },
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
 * `session_view` with the gateway's `name`, `name_source`, `last_input_at` and
 * `last_activity_at`, and `run` on a service's background run.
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
    // Connected, as an EventSource says once its listeners are in place.
    queueMicrotask(() => {
      if (this.readyState !== 2) this.emit('open', '');
    });
  }
  static latest(): FakeSource {
    const s = FakeSource.opened.at(-1);
    if (!s) throw new Error('no stream was opened');
    return s;
  }
  /** The open stream of every session's events, which carries the `outbox` events. */
  static list(): FakeSource {
    const s = [...FakeSource.opened]
      .reverse()
      .find((o) => o.readyState !== 2 && !o.url.includes('&session='));
    if (!s) throw new Error('no list stream is open');
    return s;
  }
  /** Sends `outbox` events, as the gateway does for each change to a message or hold. */
  outbox(...updates: unknown[]) {
    for (const u of updates) this.emit('outbox', JSON.stringify(u));
  }
  /** The EventSource reconnecting by itself (after a dropped connection). */
  reconnect() {
    this.emit('open', '');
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

type Json = Record<string, unknown>;

/** The gateway client's routes for the owner's messages and stops. */
export type OutboxRoutes = Pick<
  Gateway,
  'postMessage' | 'messages' | 'takeBack' | 'sendMessage' | 'stop' | 'liftHold'
>;

/** The chat store's state as at start-up, for resetting the app's store between tests. */
export const CHAT_RESET = {
  listed: false,
  stream: { state: 'idle' as const },
  transcripts: {},
  actions: {},
  outbox: EMPTY_OUTBOX,
  outboxRead: { state: 'idle' as const },
  drafts: {},
  askedAgain: {},
};

/** An answer of the fake gateway: its status and JSON body. */
export interface FakeAnswer {
  status: number;
  body: unknown;
}

const ok = (body: unknown): FakeAnswer => ({ status: 200, body });
const gatewayRefusal = (status: number, code: string): FakeAnswer => ({
  status,
  body: { gateway: { code } },
});

/** The kernel's answer to a stop command: admitted. */
export const stopAdmitted = (): Json => ({
  answer: 'result',
  result: { answer: 'admitted', receipt: { command: 'c', step: 1 } },
});

/**
 * The gateway's outbox and holds (apps/gateway `deliver`), as far as a device
 * sees them: it stores the owner's messages by ID once, takes back and sends
 * again by the gateway's rules, and records stops. What the gateway would do
 * next (send a message, record a steer's outcome) the test does with `set`,
 * and sends as an `outbox` event.
 */
export class FakeOutbox {
  messages = new Map<string, Json>();
  holds = new Map<string, Json>();
  /** Every stop the gateway has a record of, by its ID, kept after its hold lifts. */
  stops = new Map<string, Json>();
  /** Every request, in order: `post`, `take_back`, `send`, `stop`, `lift`, `list`. */
  requests: { kind: string; body?: unknown; id?: string }[] = [];
  /** Answers a request instead, when it returns one (a lost answer, a refusal). */
  intercept: (kind: string) => FakeAnswer | undefined = () => undefined;
  /** What the kernel answers each stop command. */
  stopAnswer: (params: Json) => Json = stopAdmitted;
  /** Whether a stop's hold is in the store (`false`: the gateway's local file only). */
  recorded = true;
  /** The gateway cannot be reached: every route's request fails as the network would. */
  offline = false;
  private seq = 0;

  /** Changes a message as the gateway would, and returns its `outbox` event. */
  set(id: string, change: Json): { message: Json } {
    const m = this.messages.get(id);
    if (!m) throw new Error(`no message ${id}`);
    const next: Json = { ...m, ...change, rev: (m.rev as number) + 1 };
    for (const k of ['behind', 'outcome', 'code', 'lost']) if (!(k in change)) delete next[k];
    this.messages.set(id, next);
    return { message: next };
  }

  /** The `outbox` event of a session's hold as it is now. */
  holdEvent(session: string): { hold: { session: string; hold: Json | null } } {
    return { hold: { session, hold: this.holds.get(session) ?? null } };
  }

  /** The requests of one kind, in order. */
  of(kind: string) {
    return this.requests.filter((r) => r.kind === kind);
  }

  private answer(kind: string, body?: unknown, id?: string): FakeAnswer | undefined {
    this.requests.push({ kind, ...(body !== undefined ? { body } : {}), ...(id ? { id } : {}) });
    return this.intercept(kind);
  }

  post(body: { id: string; session: string; text: string }): FakeAnswer {
    const early = this.answer('post', body);
    if (early) return early;
    const have = this.messages.get(body.id);
    if (have) {
      return have.session === body.session && have.text === body.text
        ? ok({ message: have })
        : gatewayRefusal(409, 'id_reused');
    }
    const m: Json = {
      id: body.id,
      session: body.session,
      text: body.text,
      seq: ++this.seq,
      rev: 1,
      state: 'waiting',
      behind: { reason: 'queued' },
      as_turn: false,
      attempts: 0,
      unsettled: false,
    };
    this.messages.set(body.id, m);
    // The owner writing lifts the session's hold.
    this.holds.delete(body.session);
    return ok({ message: m });
  }

  takeBack(id: string): FakeAnswer {
    const early = this.answer('take_back', undefined, id);
    if (early) return early;
    const m = this.messages.get(id);
    if (!m) return gatewayRefusal(404, 'unknown_message');
    // A take-back already carried out answers the same message again
    // (deliver.rs `take_back`).
    if (m.state === 'taken_back') return ok({ message: m });
    if (!['waiting', 'kept', 'refused'].includes(m.state as string) || m.unsettled) {
      return gatewayRefusal(409, 'not_waiting');
    }
    return ok(this.set(id, { state: 'taken_back' }));
  }

  send(id: string): FakeAnswer {
    const early = this.answer('send', undefined, id);
    if (early) return early;
    const m = this.messages.get(id);
    if (!m) return gatewayRefusal(404, 'unknown_message');
    if (m.state !== 'kept' && m.state !== 'refused') return gatewayRefusal(409, 'not_waiting');
    this.holds.delete(m.session as string);
    // One kept while its command's answer was lost goes back to sending that
    // same command, which the kernel answers once; any other waits again
    // (deliver.rs `send_again`).
    const again = m.unsettled === true && m.attempt !== undefined;
    return ok(
      this.set(
        id,
        again
          ? { state: 'sending', seq: ++this.seq, unsettled: false }
          : { state: 'waiting', behind: { reason: 'queued' }, seq: ++this.seq, unsettled: false },
      ),
    );
  }

  stop(body: { id: string; session: string; commands: Json[] }): FakeAnswer {
    const early = this.answer('stop', body);
    if (early) return early;
    // The same request twice has one effect: the commands must match, or the
    // stop's ID was reused.
    const same = (h: Json) =>
      h.session === body.session &&
      (h.commands as Json[]).length === body.commands.length &&
      (h.commands as Json[]).every(
        (c, i) => JSON.stringify(c.params) === JSON.stringify(body.commands[i]),
      );
    const have = this.holds.get(body.session);
    if (have && have.stop === body.id) {
      // The same stop again sends only its commands without an answer.
      if (!same(have)) return gatewayRefusal(409, 'id_reused');
      const commands = (have.commands as Json[]).map((c) =>
        c.answer === 'none' || c.answer === 'gateway'
          ? { params: c.params, ...this.stopAnswer(c.params as Json) }
          : c,
      );
      const hold = { ...have, commands };
      this.holds.set(body.session, hold);
      this.stops.set(body.id, hold);
      return ok({ hold });
    }
    // A stop already made, whose hold has lifted or been replaced: answered
    // from its record. No hold is placed again and nothing is forwarded.
    const record = this.stops.get(body.id);
    if (record) return same(record) ? ok({ hold: record }) : gatewayRefusal(409, 'id_reused');
    const commands = body.commands.map((params) => ({ params, ...this.stopAnswer(params) }));
    const hold: Json = {
      session: body.session,
      stop: body.id,
      placed_at_ms: 1_797_000_000_000,
      commands,
      recorded: this.recorded,
    };
    this.holds.set(body.session, hold);
    this.stops.set(body.id, hold);
    // A stop keeps back the session's waiting messages; one whose command's
    // answer was lost is kept unsettled (deliver.rs `settle`).
    for (const [id, m] of this.messages) {
      if (m.session !== body.session) continue;
      if (m.state === 'waiting') this.set(id, { state: 'kept' });
      else if (m.state === 'sending') this.set(id, { state: 'kept', unsettled: true });
    }
    return ok({ hold });
  }

  lift(session: string): FakeAnswer {
    const early = this.answer('lift', undefined, session);
    if (early) return early;
    this.holds.delete(session);
    return ok({});
  }

  list(): FakeAnswer {
    const early = this.answer('list');
    if (early) return early;
    return ok({
      messages: [...this.messages.values()]
        .filter((m) => m.state !== 'sent' && m.state !== 'taken_back')
        .sort((a, b) => (a.seq as number) - (b.seq as number)),
      holds: [...this.holds.values()],
    });
  }

  /** The gateway's answer to one of the outbox routes, or undefined for another route. */
  route(url: string, init?: RequestInit): FakeAnswer | undefined {
    const body = init?.body ? (JSON.parse(String(init.body)) as Json) : undefined;
    if (url === '/api/messages') {
      return init?.method === 'POST'
        ? this.post(body as { id: string; session: string; text: string })
        : this.list();
    }
    const msg = /^\/api\/messages\/([^/]+)\/(take-back|send)$/.exec(url);
    if (msg) {
      const id = decodeURIComponent(msg[1]);
      return msg[2] === 'send' ? this.send(id) : this.takeBack(id);
    }
    if (url === '/api/stop') {
      return this.stop(body as { id: string; session: string; commands: Json[] });
    }
    const lift = /^\/api\/holds\/([^/]+)\/lift$/.exec(url);
    if (lift) return this.lift(decodeURIComponent(lift[1]));
    return undefined;
  }

  /** The gateway client's outbox methods, over this fake. */
  gateway(): OutboxRoutes {
    const g = createGateway(this.fetch);
    return {
      postMessage: g.postMessage,
      messages: g.messages,
      takeBack: g.takeBack,
      sendMessage: g.sendMessage,
      stop: g.stop,
      liftHold: g.liftHold,
    };
  }

  /** `fetch` for the outbox routes, for `createGateway`. */
  fetch = async (url: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    if (this.offline) throw new TypeError('fetch failed');
    // Held open before the listing answers, so a test can interleave an
    // event with a listing that started before it. Only when set: the
    // hook must not add a turn of its own to every listing's timing.
    if (this.beforeList && String(url) === '/api/messages' && init?.method !== 'POST') {
      await this.beforeList();
    }
    const a = this.route(String(url), init);
    if (!a) return new Response('{}', { status: 404 });
    return new Response(JSON.stringify(a.body), {
      status: a.status,
      headers: { 'Content-Type': 'application/json' },
    });
  };

  /** Awaited before `GET /api/messages` answers, so an event can arrive meanwhile. */
  beforeList?: () => Promise<void>;
}
