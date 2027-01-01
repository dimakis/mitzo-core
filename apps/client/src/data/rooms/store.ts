// The rooms controller: it follows an open room's entries from its cursor,
// folds them (`room.ts`), and sends the owner's acts. A member's own state is
// not here: it is the kernel's, and the chat controller already follows it.
//
// No service answers these routes yet (docs/rooms.md section 9, slice 1). They
// are this client's proposal, kept in this file so that it alone changes.

import { create } from 'zustand';
import { envelopeFor, useChat, type CommandEnvelope } from '../chat/store';
import { openStream, type EventSourceFactory } from '../events';
import { follow, type StreamState } from '../follower';
import { callGateway } from '../gateway';
import { parseEntry, type Entry, type Tap } from './entries';
import { applyEntries, EMPTY_ROOM, entryAfter, presentMembers, type Room } from './room';

/** One of the owner's posts, as this device wrote it, until the room's log has it. */
export interface PendingPost {
  id: string;
  room: string;
  text: string;
  /** The members it goes to, from the picker and never from its text. */
  mentions: string[];
  /** The message it points at ("Mention with this"). */
  link?: number;
  /** The gateway has it; only its entry in the log is still to come. */
  accepted?: boolean;
}

/** What the composer holds for a room, until it is posted. */
export type Draft = Pick<PendingPost, 'text' | 'mentions' | 'link'>;
export const EMPTY_DRAFT: Draft = { text: '', mentions: [] };

export interface OpenRoom {
  room: Room;
  stream: StreamState;
}

export const roomKey = {
  post: (id: string) => `room-post:${id}`,
  /** An answer to the room's hold. */
  tap: (room: string) => `room-tap:${room}`,
  stop: (room: string) => `room-stop:${room}`,
  budget: (room: string) => `room-budget:${room}`,
  /** The composer's Stop, for one member's current turn. */
  cancel: (session: string) => `room-cancel:${session}`,
};

/** The gateway's ID for the owner's post as one member's message, which joins its outbox to the room. */
export const messageIdFor = (post: string, handle: string) => `${post}.${handle}`;

export interface RoomsState {
  rooms: Record<string, OpenRoom>;
  posts: Record<string, PendingPost>;
  drafts: Record<string, Draft>;
  setDraft(room: string, to: Partial<Draft>): void;
  /** Follows the room's entries after its cursor. Returns a function that stops. */
  openRoom(room: string): () => void;
  post(room: string, post: Draft): Promise<boolean>;
  /** Puts a post the gateway refused back in the composer. */
  takeBack(id: string): void;
  /** Answers the room's hold (section 4.5). */
  tap(room: string, tap: Tap): Promise<boolean>;
  /**
   * Cancels the members' current turns and changes nothing else: "stop
   * talking" (decision 11).
   */
  stopTalking(room: string): Promise<void>;
  /** Stops the named members, or every member: the room is held and each one restarted (section 4.6). */
  stop(room: string, handles?: string[]): Promise<boolean>;
  setBudget(room: string, budget: number): Promise<boolean>;
}

export interface RoomsDeps {
  factory?: EventSourceFactory;
  fetchImpl?: typeof fetch;
  /** Runs a flush of queued entries; a frame later by default. */
  schedule?: (flush: () => void) => void;
  newId?: () => string;
}

const CLOSED_ROOM: OpenRoom = { room: EMPTY_ROOM, stream: { state: 'idle' } };

export function createRoomsStore(deps: RoomsDeps = {}) {
  const schedule = deps.schedule ?? ((f) => setTimeout(f, 16));
  const newId = deps.newId ?? (() => crypto.randomUUID());
  const path = (room: string, act: string) => `/api/rooms/${encodeURIComponent(room)}/${act}`;

  /** Sends one act of the owner's under `key`, with its own request ID, so a retry has one effect. */
  const act = (
    key: string,
    room: string,
    what: string,
    body: Record<string, unknown>,
    /** Called once the gateway accepts it, also when that is a retry. */
    onAccepted?: () => void,
  ) => {
    const init: RequestInit = {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ id: newId(), ...body }),
    };
    return useChat.getState().perform(key, async () => {
      const answer = await callGateway(path(room, what), init, { fetchImpl: deps.fetchImpl });
      if (answer.ok) onAccepted?.();
      return answer;
    });
  };

  return create<RoomsState>()((set, get) => {
    const setRoom = (id: string, to: Partial<OpenRoom>) =>
      set((s) => ({ rooms: { ...s.rooms, [id]: { ...(s.rooms[id] ?? CLOSED_ROOM), ...to } } }));
    const roomOf = (id: string) => get().rooms[id]?.room ?? EMPTY_ROOM;

    /** The posts the log now has are no longer this device's to show. */
    function settlePosts(entries: readonly Entry[]) {
      for (const e of entries) {
        if (e.kind !== 'message' || e.post === undefined || !get().posts[e.post]) continue;
        const { [e.post]: _recorded, ...posts } = get().posts;
        set({ posts });
        useChat.getState().dismiss(roomKey.post(e.post));
      }
    }

    return {
      rooms: {},
      posts: {},
      drafts: {},

      setDraft(room, to) {
        set((s) => ({
          drafts: { ...s.drafts, [room]: { ...(s.drafts[room] ?? EMPTY_DRAFT), ...to } },
        }));
      },

      openRoom(id) {
        const stop = follow<Entry>({
          about: { room: id },
          open: (after, on) =>
            openStream(
              `${path(id, 'entries')}?after=${encodeURIComponent(after)}`,
              { entry: (m) => on.onEvent(parseEntry(m.lastEventId, m.data)) },
              on.onEnd,
              deps.factory,
            ),
          isAfter: entryAfter,
          cursor: () => roomOf(id).cursor,
          schedule,
          setStream: (stream) => setRoom(id, { stream }),
          fold(entries) {
            setRoom(id, { room: applyEntries(roomOf(id), entries) });
            settlePosts(entries);
          },
        });
        return () => {
          stop();
          setRoom(id, { stream: { state: 'idle' } });
        };
      },

      async post(room, { text, mentions, link }) {
        const id = newId();
        set((s) => ({ posts: { ...s.posts, [id]: { id, room, text, mentions, link } } }));
        return act(roomKey.post(id), room, 'posts', { id, text, mentions, link }, () =>
          // Its entry can come before this answer, and then it is settled already.
          set((s) => (s.posts[id] ? { posts: { ...s.posts, [id]: { ...s.posts[id], accepted: true } } } : s)),
        );
      },

      takeBack(id) {
        const post = get().posts[id];
        // One whose answer was lost may be in the room already: it is sent
        // again, never taken back.
        if (!post || useChat.getState().actions[roomKey.post(id)]?.state !== 'refused') return;
        const { [id]: _taken, ...posts } = get().posts;
        set({ posts });
        useChat.getState().dismiss(roomKey.post(id));
        // After anything already written there, which keeps its own recipients.
        const have = get().drafts[post.room] ?? EMPTY_DRAFT;
        const { text, mentions, link } = post;
        get().setDraft(
          post.room,
          have.text.trim() ? { text: `${have.text}\n${text}` } : { text, mentions, link },
        );
      },

      async tap(room, tap) {
        const hold = roomOf(room).hold;
        return hold ? act(roomKey.tap(room), room, 'taps', { hold: hold.seq, tap }) : false;
      },

      async stopTalking(room) {
        const { sessions, command } = useChat.getState();
        await Promise.all(
          presentMembers(roomOf(room)).map(({ session }) => {
            const turn = sessions[session]?.view.turn;
            return turn && turn.state !== 'ended'
              ? command(roomKey.cancel(session), { method: 'turn.cancel', session, turn: turn.turn })
              : false;
          }),
        );
      },

      async stop(room, handles) {
        const { sessions } = useChat.getState();
        const members = presentMembers(roomOf(room)).filter((m) => !handles || handles.includes(m.handle));
        const commands: CommandEnvelope[] = [];
        for (const { session, handle } of members) {
          const view = sessions[session]?.view;
          // The stop still names it, so the room's own step covers it.
          if (!view) {
            console.warn('[mitzo] no restart for a member whose state is not read', {
              stage: 'room_stop',
              code: 'unknown_session',
              room,
              handle,
            });
            continue;
          }
          if (view.state === 'closed' || view.state === 'abandoned') continue;
          const body = { method: 'session.restart', session, instance: view.instance };
          const made = envelopeFor(body, newId());
          if ('refusal' in made) {
            return useChat.getState().perform(roomKey.stop(room), async () => ({ ok: false, refusal: made.refusal }));
          }
          commands.push(made.envelope);
        }
        return act(roomKey.stop(room), room, 'stop', { members: members.map((m) => m.handle), commands });
      },

      async setBudget(room, budget) {
        return act(roomKey.budget(room), room, 'budget', { budget });
      },
    };
  });
}

/** The app's rooms. */
export const useRooms = createRoomsStore();
