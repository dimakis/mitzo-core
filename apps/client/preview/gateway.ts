// The preview's gateway: it answers the client's requests and its event stream
// from one made-up state (data/states.ts), in the page, and its commands
// change that state. What a chat shows is never written twice: every session's
// view is the client's own fold of this gateway's event log.
//
// A request it has no answer for is refused and reported through `tell`,
// which shows it on the page. Answer a new one by adding it to `routes` or
// `commands`.

import {
  applyEvents,
  chatName,
  EMPTY_CHATS,
  isAfter,
  pendingApprovals,
  type ChatSession,
  type TranscriptItem,
} from '../src/data/chat/model';
import {
  asEvent,
  assistant,
  FakeOutbox,
  FakeSource,
  opening,
  prompt,
  proposed,
  stopAdmitted,
  wireView,
  type FakeAnswer,
  type Wire,
} from '../src/data/chat/test-fixtures';
import type { NeedsYouItem } from '../src/data/gateway';
import {
  approvalItem,
  budgetItem,
  unavailableItem,
  unknownItem,
  viewOf,
} from '../src/data/needs-you/test-fixtures';
import { EARLIER_REVISION, json, opened, REVISION, told as toldText, type Ask } from '../src/data/open/test-fixtures';
import { stubFetch } from '../src/data/work/stub';
import type { PreviewState } from './data/states';
import { DAY, turnId, type Step } from './story';

type Json = Record<string, unknown>;
type Command = { method: string; session?: string } & Json;
type Op = Extract<TranscriptItem, { kind: 'op' }>;

/** What the agent says to a message written in the preview. */
export const REPLY = `This is a **made-up reply**: no agent runs in the preview.

It shows how an answer looks, with its tool calls gathered above it. Write again to see the next turn.`;

/** The answer of a route, or a whole response. */
type Answer = FakeAnswer | Response;
interface Request {
  /** The parts of the path that the route's pattern captured. */
  ids: string[];
  body: Json;
}

const ok = (body: unknown = {}): FakeAnswer => ({ status: 200, body });
const gatewayRefuses = (status: number, code: string): FakeAnswer => ({ status, body: { gateway: { code } } });
const kernelRefuses = (code: string): FakeAnswer => ({ status: 409, body: { refused: { code } } });

const text = (v: unknown): string => (typeof v === 'string' ? v : '');

export interface PreviewGatewayOptions {
  state: PreviewState;
  /** Shows a message on the page: something the preview can't do. */
  tell(message: string): void;
  /** How fast the agent works; 0 in tests. */
  pace?: number;
}

export function createPreviewGateway({ state, tell, pace = 1 }: PreviewGatewayOptions) {
  const world = state.world(Date.now());
  const reachable = world.kernel.state === 'connected';

  // ---- The log, and the sessions as the client folds them ----

  const log: Wire[] = [];
  let chats = EMPTY_CHATS;
  /** What a session's events do not carry. */
  const names = new Map(world.chats.map((c) => [c.id, c]));
  const policies = new Map<string, number>();
  const harnesses = new Map<string, string>();
  const revisions = new Map<string, number>();
  const streams = new Set<FakeSource>();

  function append({ at, session, type, data, command }: Step) {
    const revision = (revisions.get(session ?? '') ?? 0) + 1;
    if (session) revisions.set(session, revision);
    const wire: Wire = {
      cursor: `c1.${log.length + 1}.0`,
      epoch: 1,
      at,
      ...(session ? { session, session_revision: revision } : {}),
      ...(command ? { command_id: command } : {}),
      type,
      data,
    };
    log.push(wire);
    chats = applyEvents(chats, [asEvent(wire)]);
    for (const s of streams) if (follows(s, wire)) s.send(wire);
  }

  world.chats
    .flatMap((c) => c.steps)
    .sort((a, b) => a.at - b.at)
    .forEach(append);

  const head = () => log.at(-1)?.cursor ?? 'start';

  /** Adds an event that happens now. */
  const now = (session: string | undefined, type: Step['type'], data: Json = {}, command?: string) =>
    append({ at: Date.now(), type, data, ...(session ? { session } : {}), ...(command ? { command } : {}) });

  const live = (s: ChatSession | undefined) =>
    s?.view.turn && s.view.turn.state !== 'ended' ? s.view.turn.turn : undefined;

  const sessionOf = (id: string | undefined) => (id === undefined ? undefined : chats.sessions[id]);

  function viewOfSession(s: ChatSession) {
    const { session } = s.view;
    const known = names.get(session);
    return wireView(session, {
      ...s.view,
      policy_revision: policies.get(session) ?? 1,
      budget: s.view.budget ?? 0,
      spent: s.view.spent ?? 0,
      name: known?.name ?? chatName(s),
      name_source: known || s.firstLine ? 'first_input' : 'number',
      ...(s.ownerWrote ? { last_input_at: s.lastOwnerInputAt } : {}),
      ...(s.lastActivityAt ? { last_activity_at: s.lastActivityAt } : {}),
      ...(known?.run ? { run: known.run } : {}),
    });
  }

  const sessionRead = (member: string, value: unknown): FakeAnswer =>
    reachable
      ? ok({ result: { cursor: head(), [member]: value } })
      : gatewayRefuses(503, 'kernel_unreachable');

  // ---- What needs the owner ----

  const unknowns = (s: ChatSession) =>
    s.items.filter((i): i is Op => i.kind === 'op' && i.status === 'outcome_unknown');

  /** An item about one call, with that call's own words in place of the fixture's. */
  const aboutCall = (item: NeedsYouItem, s: ChatSession, op: Op, detail: Json): NeedsYouItem => ({
    ...item,
    reason: op.reason ?? item.reason,
    since: op.at,
    cursor: op.key,
    session_revision: s.view.session_revision,
    mode: s.view.mode,
    detail: { ...item.detail, turn: op.turn, tool: op.tool, ...detail },
  });

  /** What the chats themselves say needs the owner, then what the state adds. */
  function needsYou(): NeedsYouItem[] {
    const said = Object.values(chats.sessions).flatMap((s): NeedsYouItem[] => {
      const { session, state: at, session_revision, budget, spent } = s.view;
      const mine = { since: s.lastAt, cursor: s.lastCursor, mode: s.view.mode };
      const calls = [
        ...pendingApprovals(s).map((op) =>
          aboutCall(approvalItem(session, op.op, op.approval?.id), s, op, {
            expires_at: op.approval?.expiresAt,
          }),
        ),
        ...unknowns(s).map((op) => aboutCall(unknownItem(session, op.op), s, op, {})),
      ];
      if (at === 'closed' || at === 'abandoned') return [];
      if (at === 'unavailable') calls.push({ ...unavailableItem(session, session_revision), ...mine });
      if (budget !== undefined && (spent ?? 0) >= budget) {
        calls.push({ ...budgetItem(session), ...mine, detail: { budget, spent } });
      }
      return calls;
    });
    const items = [...said, ...world.needs];
    return [
      ...items.filter((i) => i.group === 'blocking'),
      ...items.filter((i) => i.group === 'decision'),
    ];
  }

  /** A command settles the state's own items that offered it. */
  function settle(command: Command) {
    world.needs = world.needs.filter(
      (i) =>
        !i.resolve.some(
          (r) =>
            r.by === 'command' &&
            r.command.method === command.method &&
            r.command.session === command.session &&
            r.command.op === command.op,
        ),
    );
  }

  // ---- The agent ----

  const later = (ms: number, step: () => void) => void setTimeout(step, ms * pace);

  /** Plays `steps` one after another while the turn still runs. */
  function play(session: string, turn: string, steps: (() => void)[]) {
    const [step, ...rest] = steps;
    if (!step) return;
    later(700, () => {
      if (sessionOf(session)?.view.turn?.state !== 'running' || live(sessionOf(session)) !== turn) return;
      step();
      play(session, turn, rest);
    });
  }

  function finishTurn(session: string, turn: string, reason = 'completed') {
    const spent = (sessionOf(session)?.view.spent ?? 0) + 2;
    world.day = { ...world.day, count: world.day.count + 2 };
    now(session, 'budget.count', { session_count: spent });
    now(session, 'turn.ended', { turn, reason });
    deliverNext(session);
  }

  function reply(session: string, turn: string) {
    const op = `p1.${log.length}`;
    play(session, turn, [
      () => {
        now(session, 'op.proposed', proposed(op, turn, 'Read', { file_path: 'README.md' }));
        now(session, 'op.dispatching', { op });
      },
      () => now(session, 'op.completed', { op, content: { result: '# A made-up project\n\nNothing here is real.' } }),
      () => now(session, 'turn.content', assistant(turn, REPLY)),
      () => finishTurn(session, turn),
    ]);
  }

  /** Ends the turn, and whatever call it waits on. */
  function cancelTurn(session: string) {
    const s = sessionOf(session);
    const turn = live(s);
    if (!s || !turn) return;
    now(session, 'turn.cancelling', { turn, cause: 'owner' });
    for (const op of pendingApprovals(s)) now(session, 'op.cancelled', { op: op.op, cause: 'owner' });
    for (const i of s.items) {
      if (i.kind === 'op' && i.status === 'dispatching') now(session, 'op.interrupted', { op: i.op });
    }
    now(session, 'turn.ended', { turn, reason: 'cancelled' });
  }

  function launch(session: string) {
    const v = sessionOf(session)?.view;
    const instance = (v?.instance ?? 0) + 1;
    const digest = sessionOf(session)?.instructions ?? undefined;
    now(session, 'session.opening', { ...opening(v?.mode, digest), instance });
    now(session, 'session.open', { instance });
  }

  function stopAgent(session: string, cause: string) {
    cancelTurn(session);
    now(session, 'session.stopping', { cause });
    now(session, 'session.quiesced');
  }

  // ---- The owner's messages (the fake outbox stores them; this sends them) ----

  const outbox = new FakeOutbox();
  // The last update told of each message and hold, and the sessions ever held.
  const told = new Map<string, string>();
  const held = new Set<string>();

  /** Tells every open page what changed in the outbox, as the gateway does. */
  function tellOutbox() {
    const updates = new Map<string, unknown>();
    for (const [id, message] of outbox.messages) updates.set(`message ${id}`, { message });
    // A hold that was lifted is told once more, as none.
    for (const session of outbox.holds.keys()) held.add(session);
    for (const session of held) updates.set(`hold ${session}`, outbox.holdEvent(session));
    for (const [key, update] of updates) {
      const is = JSON.stringify(update);
      if (told.get(key) === is) continue;
      told.set(key, is);
      for (const s of streams) if (sessionFilter(s) === null) s.outbox(update);
    }
  }

  const change = (id: string, to: Json) => {
    outbox.set(id, to);
    tellOutbox();
  };

  /** Sends the session's oldest waiting message, if the session can take it. */
  function deliverNext(session: string) {
    const waiting = [...outbox.messages.values()]
      .filter((m) => m.session === session && m.state === 'waiting')
      .sort((a, b) => Number(a.seq) - Number(b.seq))[0];
    if (!waiting) return;
    const id = text(waiting.id);
    const s = sessionOf(session);
    const command = `gw.${id}.1`;
    const sent = { attempt: { params: { id: command } }, attempts: 1 };
    if (!reachable) {
      change(id, { state: 'waiting', behind: { reason: 'gateway', code: 'kernel_unreachable' } });
      return;
    }
    if (!s || s.view.state === 'closed' || s.view.state === 'abandoned') {
      change(id, { state: 'refused', code: 'closed' });
      return;
    }
    if (s.view.state === 'unavailable' || unknowns(s).length > 0) {
      change(id, { state: 'refused', code: s.view.state === 'unavailable' ? 'unavailable' : 'outcome_unknown' });
      return;
    }
    const running = live(s);
    const n = log.length;
    if (!running) {
      if (s.view.state !== 'open') launch(session);
      const turn = turnId(session, n);
      now(session, 'turn.started', prompt(turn, text(waiting.text)), command);
      change(id, { state: 'sent', outcome: 'turn', ...sent });
      reply(session, turn);
      return;
    }
    const harness = world.manifests.find((m) => m.harness === harnesses.get(session));
    if (harness && !harness.capabilities.steering) {
      change(id, { state: 'waiting', behind: { reason: 'turn' } });
      return;
    }
    if (s.view.steer_pending) {
      change(id, { state: 'waiting', behind: { reason: 'pending_steer' } });
      return;
    }
    const steer = turnId(session, n);
    const about = { steer, turn: running };
    now(session, 'turn.steer', { ...about, origin: 'owner', content: { text: waiting.text } }, command);
    change(id, { state: 'steered', ...sent });
    later(500, () => now(session, 'steer.written', about));
    later(1_200, () => {
      if (live(sessionOf(session)) !== running) {
        now(session, 'steer.discarded', { ...about, cause: 'left_over' });
        change(id, { state: 'sent', outcome: 'discarded', ...sent });
        return;
      }
      now(session, 'steer.taken', about);
      change(id, { state: 'sent', outcome: 'taken', ...sent });
      deliverNext(session);
    });
  }

  // ---- Commands ----

  const admitted = (body: Json = {}): FakeAnswer =>
    ok({ result: { answer: 'admitted', receipt: { step: log.length, ...body } } });

  /** What each command does, for the kernel's methods that a screen sends. */
  const commands: Record<string, (c: Command, session: string, id: string) => Answer> = {
    'session.open'(c, _none, id) {
      const config = c.config as {
        harness: string;
        mode: string;
        budget: number;
        instructions: string;
      };
      const session = String(Math.max(0, ...Object.keys(chats.sessions).map(Number)) + 1);
      harnesses.set(session, config.harness);
      now(session, 'session.opening', opening(config.mode, config.instructions));
      now(session, 'session.open', { instance: 1 });
      now(session, 'budget.session', { value: config.budget });
      return opened(session, id);
    },
    'session.set_mode'(c, session) {
      const policy = policies.get(session) ?? 1;
      if (c.expect_policy !== policy) return kernelRefuses('stale');
      policies.set(session, policy + 1);
      now(session, 'session.mode_changed', { mode: c.mode, policy_revision: policy + 1 });
      return admitted();
    },
    'session.close'(_c, session) {
      cancelTurn(session);
      now(session, 'session.stopping', { cause: 'close' });
      now(session, 'session.closed');
      return admitted();
    },
    'session.restart'(c, session) {
      stopAgent(session, 'restart');
      // One that names the instance it ends only stops ("Stop everything").
      if (c.instance === undefined) launch(session);
      return admitted();
    },
    'session.retry_containment'(_c, session) {
      now(session, 'session.quiesced');
      return admitted();
    },
    'session.abandon'(_c, session) {
      now(session, 'session.abandoned');
      return admitted();
    },
    'op.approve'(c, session) {
      const op = pendingApprovals(chats.sessions[session]).find((o) => o.op === c.op);
      if (!op) return kernelRefuses('stale');
      const { result, reply: said } = names.get(session)?.approved ?? { result: 'Done.', reply: REPLY };
      now(session, 'op.dispatching', { op: op.op });
      play(session, op.turn, [
        () => now(session, 'op.completed', { op: op.op, content: { result } }),
        () => now(session, 'turn.content', assistant(op.turn, said)),
        () => finishTurn(session, op.turn),
      ]);
      return admitted();
    },
    'op.reject'(c, session) {
      const op = pendingApprovals(chats.sessions[session]).find((o) => o.op === c.op);
      if (!op) return kernelRefuses('stale');
      now(session, 'op.denied', { op: op.op, reason: 'approver' });
      play(session, op.turn, [
        () => now(session, 'turn.content', assistant(op.turn, 'You rejected that, so I didn’t run it. What should I do instead?')),
        () => finishTurn(session, op.turn),
      ]);
      return admitted();
    },
    'op.acknowledge'(c, session) {
      now(session, 'op.unknown_acknowledged', { op: c.op });
      return admitted();
    },
    'budget.set_session'(c, session) {
      now(session, 'budget.session', { value: c.value });
      return admitted();
    },
    'budget.set_cap'(c) {
      world.day = { count: world.day.count, ...(typeof c.value === 'number' ? { cap: c.value } : {}) };
      now(undefined, 'budget.cap', { value: c.value });
      return admitted();
    },
    'turn.cancel'(_c, session) {
      cancelTurn(session);
      return admitted();
    },
  };

  function command({ id, command: c }: Json): Answer {
    const body = c as Command;
    if (!reachable) return gatewayRefuses(503, 'kernel_unreachable');
    const run = Object.hasOwn(commands, body.method) ? commands[body.method] : undefined;
    if (!run) return unanswered(`the command ${body.method}`);
    if (body.session !== undefined && !sessionOf(body.session)) return kernelRefuses('closed');
    const answer = run(body, body.session ?? '', text(id));
    if (answer.status === 200) settle(body);
    return answer;
  }

  outbox.stopAnswer = (params) => {
    void command(params);
    return stopAdmitted();
  };

  // ---- What a chat is told ----

  const noKnowledge = (why: string): FakeAnswer => ({
    status: 409,
    body: { gateway: { code: 'knowledge_unavailable', why } },
  });

  async function prepare(ask: Ask): Promise<Answer> {
    if (ask.knowledge === 'latest' && 'why' in world.knowledge) return noKnowledge(world.knowledge.why);
    const made = await toldText(ask);
    return ok(world.toldChanged ? { ...made, text: `${made.text} And more.` } : made);
  }

  /** The made-up text of `digest`: one of the few there are. */
  async function toldBefore(digest: string): Promise<Answer> {
    for (const revision of [REVISION, EARLIER_REVISION]) {
      for (const knowledge of ['latest', 'none']) {
        for (const working_copy of [true, false]) {
          const made = await toldText({ working_copy, knowledge }, revision);
          if (made.digest === digest) return ok(made);
        }
      }
    }
    return gatewayRefuses(404, 'unknown_instructions');
  }

  // ---- Requests ----

  const me = () => ({
    device: world.devices.find((d) => d.self)?.device ?? 'iPhone',
    expires_at: world.devices.find((d) => d.self)?.expiresAt ?? Date.now() + 30 * DAY,
  });

  const routes: [method: 'GET' | 'POST', path: RegExp, answer: (r: Request) => Answer | Promise<Answer>][] = [
    ['GET', /^me$/, () => ok({ ...me(), kernel: world.kernel })],
    ['POST', /^sign-out$/, () => {
      world.signedIn = false;
      return ok();
    }],
    ['POST', /^command$/, ({ body }) => command(body)],
    ['GET', /^sessions$/, () => sessionRead('sessions', Object.values(chats.sessions).map(viewOfSession))],
    ['GET', /^sessions\/([^/]+)$/, ({ ids }) => {
      const s = sessionOf(ids[0]);
      return s ? sessionRead('session', viewOfSession(s)) : kernelRefuses('unknown_session');
    }],
    ['GET', /^sessions\/([^/]+)\/turns$/, ({ ids }) =>
      ok({
        cursor: head(),
        turns: log.flatMap((w, i) =>
          w.session === ids[0] && w.type === 'turn.started'
            ? [{ at: w.cursor, after: log[i - 1]?.cursor ?? 'start' }]
            : [],
        ),
      })],
    ['GET', /^needs-you$/, () =>
      ok({
        needs_you: viewOf(
          needsYou(),
          head(),
          reachable ? 'ok' : 'couldnt_check',
          reachable ? undefined : 'kernel_unreachable',
        ),
      })],
    ['POST', /^needs-you\/dismiss$/, ({ body }) => {
      world.needs = world.needs.filter((i) => i.id !== body.id);
      return ok();
    }],
    ['GET', /^devices$/, () =>
      ok({
        devices: world.devices.map(({ expiresAt, self, ...d }) => ({ ...d, expires_at: expiresAt, this: self })),
      })],
    ['POST', /^devices\/remove$/, ({ body }) => {
      world.devices = world.devices.filter((d) => d.id !== body.id);
      return ok();
    }],
    ['POST', /^devices\/renew$/, () => {
      world.devices = world.devices.map((d) => (d.self ? { ...d, expiresAt: Date.now() + 30 * DAY } : d));
      return ok(me());
    }],
    ['GET', /^manifests$/, () => sessionRead('manifests', world.manifests)],
    ['GET', /^accounts$/, () =>
      reachable
        ? ok({ result: { cursor: head(), accounts: world.accounts, refreshed: true } })
        : gatewayRefuses(503, 'kernel_unreachable')],
    ['GET', /^installation$/, () =>
      sessionRead('installation', {
        day_count: world.day.count,
        ...(world.day.cap === undefined ? {} : { daily_cap: world.day.cap }),
      })],
    ['GET', /^repositories$/, () => ok({ repositories: world.repositories.map((name) => ({ name })) })],
    ['GET', /^knowledge$/, () =>
      'why' in world.knowledge ? noKnowledge(world.knowledge.why) : ok(world.knowledge)],
    ['POST', /^instructions$/, ({ body }) => prepare(body as unknown as Ask)],
    ['GET', /^instructions\/([^/]+)$/, ({ ids }) => toldBefore(ids[0])],
    ['POST', /^working-copies$/, ({ body }) =>
      ok({ repository: body.repository, path: `/made-up/${text(body.repository)}` })],
    ['GET', /^accounts\/key-tries$/, () =>
      ok({ tries: world.keyTries.map(({ self, ...t }) => ({ ...t, this: self })) })],
    ['POST', /^accounts\/key-tries\/seen$/, ({ body }) => {
      const seen = body.ids as number[];
      world.keyTries = world.keyTries.map((t) => (seen.includes(t.id) ? { ...t, unseen: false } : t));
      return ok();
    }],
    ['GET', /^accounts\/add-key$/, () => ok({ form: 'preview' })],
    ['POST', /^accounts\/add-key$/, ({ body }) => {
      // The key itself is not read.
      const added = { label: text(body.label), kind: text(body.kind) };
      const at = Date.now();
      world.accounts = [
        ...world.accounts,
        { ...added, state: 'usable', renews: false, added_at: at, added_by: 'client' },
      ];
      world.keyTries = [
        { ...added, id: world.keyTries.length + 1, at, device: me().device, self: true, answer: 'added', unseen: false },
        ...world.keyTries,
      ];
      return ok({ result: { ready: true } });
    }],
  ];

  function unanswered(what: string): FakeAnswer {
    tell(`The preview has no answer for ${what}. Add it in apps/client/preview/gateway.ts.`);
    return gatewayRefuses(501, 'no_answer_in_the_preview');
  }

  const work = stubFetch(world.work);

  const PREFIX = '/api/';

  async function answer(url: string, init: RequestInit = {}): Promise<Answer> {
    const method = init.method ?? 'GET';
    const [path] = url.split('?');
    const route = path.startsWith(PREFIX) ? path.slice(PREFIX.length) : undefined;
    if (route === undefined) return unanswered(`${method} ${path}`);
    if (method === 'POST' && route === 'sign-in') {
      world.signedIn = true;
      return ok(me());
    }
    if (!world.signedIn) return gatewayRefuses(401, 'not_signed_in');
    if (route.startsWith('work/')) return work(url, init);
    const stored = outbox.route(path, init);
    if (stored) {
      tellOutbox();
      later(300, () => {
        for (const m of outbox.messages.values()) if (m.state === 'waiting') deliverNext(text(m.session));
      });
      return stored;
    }
    for (const [is, pattern, run] of routes) {
      const match = is === method ? pattern.exec(route) : null;
      if (!match) continue;
      return run({
        ids: match.slice(1).map(decodeURIComponent),
        body: init.body ? (JSON.parse(String(init.body)) as Json) : {},
      });
    }
    return unanswered(`${method} ${path}`);
  }

  // ---- The event stream ----

  const query = (s: FakeSource, name: string) => new URL(s.url, 'http://preview').searchParams.get(name);
  const sessionFilter = (s: FakeSource) => query(s, 'session');
  const follows = (s: FakeSource, w: Wire) => {
    const only = sessionFilter(s);
    return only === null || w.session === only;
  };

  class PreviewSource extends FakeSource {
    constructor(url: string) {
      super(url);
      // After the client's listeners are in place, as a connection opens.
      queueMicrotask(() => {
        if (this.readyState === 2) return;
        this.emit('status', JSON.stringify(world.kernel));
        if (!reachable) return;
        const after = query(this, 'after') ?? 'start';
        this.send(...log.filter((w) => follows(this, w) && (after === 'head' ? false : isAfter(w.cursor, after))));
        if (this.readyState !== 2) streams.add(this);
      });
    }
    override close() {
      super.close();
      streams.delete(this);
    }
  }

  return {
    /** The page this state opens on. */
    path: world.path,
    EventSource: PreviewSource,
    async fetch(input: RequestInfo | URL, init?: RequestInit): Promise<Response> {
      const a = await answer(String(input), init);
      return a instanceof Response ? a : json(a.status, a.body);
    },
  };
}
