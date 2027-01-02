// The owner's reactions to agents' messages (apps/gateway `reactions`;
// docs/app.md, slice 39), from today's lib/message-reactions.ts.
//
// They are for the owner alone. They go to the gateway's `/api/reactions` and
// nowhere else: no message, command or quote carries one, so no agent can
// write for it. Nothing outside the message's menu reads this store.
//
// A change shows at once. Changes to one message are sent in order, each under
// its own ID, so one whose answer was lost is sent again and has one effect.
// One that could not be saved says so, and the earlier reaction comes back.

import { create } from 'zustand';
import { loginGone } from '../follower';
import { callGateway, type Refusal, type Result } from '../gateway';
import { useSession } from '../store';

/** The levels, from best to worst, as the gateway keeps them. */
export const REACTIONS = [
  { level: 2, emoji: '❤️', label: 'Very good' },
  { level: 1, emoji: '👍', label: 'Good' },
  { level: -1, emoji: '👎', label: "Don't like it" },
  { level: -2, emoji: '😠', label: 'Very bad' },
] as const;

export const TAGS = [
  ['concise', 'Concise'],
  ['caught_it', 'Caught it'],
  ['decision_ready', 'Decision-ready'],
  ['insight', 'Insight'],
  ['wrong', 'Wrong'],
  ['lazy', 'Lazy'],
  ['sycophantic', 'Sycophantic'],
] as const;

export type Level = (typeof REACTIONS)[number]['level'];
export type Tag = (typeof TAGS)[number][0];

/** The longest why, in characters. */
export const WHY_MAX = 280;

export interface Reaction {
  level: Level;
  tags: Tag[];
  /** Why, on a negative one. */
  why?: string;
}

/** A message's lasting name in its chat: its turn and its event's cursor. */
export interface MessageName {
  turn: string;
  at: string;
}

const keyOf = (m: MessageName) => `${m.turn} ${m.at}`;

type ByMessage = Record<string, Reaction>;

export interface ChatReactions {
  /** Whether the chat's reactions could be read. */
  read: 'loading' | 'ready' | 'failed';
  /** As the gateway has them. */
  saved: ByMessage;
  /** Changed here, and not answered for yet: the newest of each message. */
  wanted: Record<string, { change: number; reaction: Reaction | null }>;
  /** The messages whose last change could not be saved, and what it was. */
  failed: Record<string, { reaction: Reaction | null }>;
}

const NONE: ChatReactions = { read: 'loading', saved: {}, wanted: {}, failed: {} };

/** What a message's menu shows of its reaction. */
export function reactionTo(c: ChatReactions | undefined, message: MessageName): Reaction | undefined {
  const key = keyOf(message);
  const wanted = c?.wanted[key];
  return wanted ? (wanted.reaction ?? undefined) : c?.saved[key];
}

export const notSaved = (c: ChatReactions | undefined, message: MessageName): boolean =>
  c?.failed[keyOf(message)] !== undefined;

/** In one form, so that two of the same can be compared. */
const inOrder = ({ level, tags, why }: Reaction): Reaction => ({
  level,
  tags: TAGS.map(([tag]) => tag).filter((t) => tags.includes(t)),
  ...(why ? { why } : {}),
});

const same = (a: Reaction | null, b: Reaction | null) => JSON.stringify(a) === JSON.stringify(b);

const isObject = (v: unknown): v is Record<string, unknown> =>
  typeof v === 'object' && v !== null && !Array.isArray(v);

/** One reaction from the gateway, or null if it does not fit. */
function parseReaction(v: unknown): (MessageName & { reaction: Reaction }) | null {
  if (!isObject(v) || typeof v.turn !== 'string' || typeof v.at !== 'string') return null;
  const level = REACTIONS.find((r) => r.level === v.level)?.level;
  if (level === undefined || !Array.isArray(v.tags)) return null;
  if (v.why !== null && typeof v.why !== 'string') return null;
  // A newer gateway's tag has no words here, and is left out.
  const reaction = inOrder({ level, tags: v.tags as Tag[], why: v.why ?? undefined });
  return { turn: v.turn, at: v.at, reaction };
}

const UNEXPECTED = { ok: false, refusal: { source: 'network', code: 'unexpected_answer' } } as const;

export interface ReactionsState {
  chats: Record<string, ChatReactions>;
  /** Reads the chat's reactions, as the gateway has them now. */
  load(session: string): Promise<void>;
  /** Gives the message this reaction, or takes its reaction away. */
  react(session: string, message: MessageName, reaction: Reaction | null): Promise<void>;
}

export interface ReactionsDeps {
  fetchImpl?: typeof fetch;
  newId?: () => string;
  /** The wait before a request whose answer was lost is made again. */
  retryMs?: number;
}

/** How often a change whose answer was lost is sent. */
const ATTEMPTS = 3;

export function createReactionsStore(deps: ReactionsDeps = {}) {
  const newId = deps.newId ?? (() => crypto.randomUUID());
  const retryMs = deps.retryMs ?? 1_000;
  const call = (path: string, init: RequestInit) =>
    callGateway(path, init, deps.fetchImpl ? { fetchImpl: deps.fetchImpl } : {});

  async function readAll(session: string): Promise<Result<ByMessage>> {
    const r = await call(`/api/reactions?session=${encodeURIComponent(session)}`, { method: 'GET' });
    if (!r.ok) return r;
    if (!isObject(r.value) || !Array.isArray(r.value.reactions)) return UNEXPECTED;
    const all: ByMessage = {};
    for (const v of r.value.reactions) {
      const one = parseReaction(v);
      if (!one) return UNEXPECTED;
      all[keyOf(one)] = one.reaction;
    }
    return { ok: true, value: all };
  }

  /** Whether the answer was lost, so that the change may have been saved. */
  const lost = (r: Refusal) => r.source === 'network' || r.code === 'outcome_unknown';

  /** Sends one change until it is answered: the same ID each time, so it is made once. */
  async function save(
    session: string,
    { turn, at }: MessageName,
    reaction: Reaction | null,
  ): Promise<Result<Reaction | null>> {
    const body = JSON.stringify({
      id: newId(),
      session,
      turn,
      at,
      level: reaction?.level ?? null,
      ...(reaction?.tags.length ? { tags: reaction.tags } : {}),
      ...(reaction?.why ? { why: reaction.why } : {}),
    });
    for (let attempt = 1; ; attempt++) {
      let r = await call('/api/reactions', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body,
      });
      if (r.ok) {
        const now = isObject(r.value) ? r.value.reaction : undefined;
        if (now === null) return { ok: true, value: null };
        const one = parseReaction(now);
        if (one) return { ok: true, value: one.reaction };
        r = UNEXPECTED;
      }
      if (!lost(r.refusal) || attempt === ATTEMPTS) return r;
      await new Promise((done) => setTimeout(done, retryMs));
    }
  }

  return create<ReactionsState>()((set, get) => {
    const change = (session: string, f: (c: ChatReactions) => ChatReactions) =>
      set((s) => ({ chats: { ...s.chats, [session]: f(s.chats[session] ?? NONE) } }));

    /** Says what did not work, never which reaction. */
    function report(stage: string, session: string, refusal: Refusal) {
      console.warn('[mitzo] reactions request failed', {
        stage,
        source: refusal.source,
        code: refusal.code,
        session,
      });
      if (loginGone(refusal)) useSession.getState().loginEnded(refusal);
    }

    let changes = 0;
    /** When each message's last change was answered, as a count of changes. */
    const answered = new Map<string, number>();
    /** The newest read of each chat: an older one's answer is dropped. */
    const reads = new Map<string, number>();
    /** The last change sent of each message, which the next waits for. */
    const queues = new Map<string, Promise<unknown>>();

    return {
      chats: {},

      async load(session) {
        const from = ++changes;
        reads.set(session, from);
        change(session, (c) => (c.read === 'failed' ? { ...c, read: 'loading' } : c));
        const r = await readAll(session);
        if (reads.get(session) !== from) return;
        if (!r.ok) {
          report('reactions_read', session, r.refusal);
          change(session, (c) => ({ ...c, read: 'failed' }));
          return;
        }
        change(session, (c) => {
          const saved = { ...r.value };
          // One answered for since the read began is newer than the read.
          for (const key of new Set([...Object.keys(saved), ...Object.keys(c.saved)])) {
            if ((answered.get(`${session} ${key}`) ?? 0) < from) continue;
            if (c.saved[key]) saved[key] = c.saved[key];
            else delete saved[key];
          }
          // A change whose answer was lost may have been saved after all.
          const failed = Object.fromEntries(
            Object.entries(c.failed).filter(([key, f]) => !same(f.reaction, saved[key] ?? null)),
          );
          return { ...c, read: 'ready', saved, failed };
        });
      },

      async react(session, message, wanted) {
        const reaction = wanted && inOrder(wanted);
        const key = keyOf(message);
        const queue = `${session} ${key}`;
        const mine = ++changes;
        change(session, (c) => {
          const { [key]: _tried, ...failed } = c.failed;
          return { ...c, failed, wanted: { ...c.wanted, [key]: { change: mine, reaction } } };
        });
        const sent = (queues.get(queue) ?? Promise.resolve()).then(() =>
          save(session, message, reaction),
        );
        queues.set(queue, sent);
        const r = await sent;
        if (queues.get(queue) === sent) queues.delete(queue);
        if (!r.ok) report('reaction_save', session, r.refusal);
        if (r.ok) answered.set(queue, ++changes);
        change(session, (c) => {
          const saved = { ...c.saved };
          if (r.ok && r.value) saved[key] = r.value;
          else if (r.ok) delete saved[key];
          // A later change of the message still shows, and answers for itself.
          if (c.wanted[key]?.change !== mine) return { ...c, saved };
          const { [key]: _answered, ...others } = c.wanted;
          const failed = r.ok ? c.failed : { ...c.failed, [key]: { reaction } };
          return { ...c, saved, wanted: others, failed };
        });
        // Its answer was lost each time: only a read says what is saved.
        if (!r.ok && lost(r.refusal)) void get().load(session);
      },
    };
  });
}

/** The app's store. */
export const useReactions = createReactionsStore();
