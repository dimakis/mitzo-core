// The two lists of sessions: the owner's chats, and the background runs of
// services (docs/app.md sections 4.4 and 4.8). Every session is in exactly
// one of them: a run is what the gateway says is one, and the rest are chats.

import { needsOwner } from './describe';
import type { ChatSession } from './model';

/** Neither closed nor abandoned. */
export const isLive = (c: ChatSession) =>
  c.view.state !== 'closed' && c.view.state !== 'abandoned';

/** When the owner last wrote to a chat, else its latest event this device saw; 0 if neither. */
export function lastWritten(c: ChatSession): number {
  return c.lastOwnerInputAt || c.lastAt;
}

export interface Groups {
  needsYou: ChatSession[];
  others: ChatSession[];
  closed: ChatSession[];
}

/** By `at`, then the newest session first. */
const latestFirst = (at: (c: ChatSession) => number) => (a: ChatSession, b: ChatSession) =>
  at(b) - at(a) || Number(b.view.session) - Number(a.view.session);

/** Those that need the owner, the rest, and the ended, each in the order given. An ended one needs nobody. */
export function grouped(all: ChatSession[]): Groups {
  const live = all.filter(isLive);
  return {
    needsYou: live.filter(needsOwner),
    others: live.filter((c) => !needsOwner(c)),
    closed: all.filter((c) => !isLive(c)),
  };
}

/** Every chat, in no order: a list keeps its own (`useChatOrder`). */
export function chatsIn(sessions: Record<string, ChatSession>): ChatSession[] {
  return Object.values(sessions).filter((c) => !c.run);
}

/** The owner's latest open chats, by when he last wrote. */
export function recentChats(sessions: Record<string, ChatSession>, count: number): ChatSession[] {
  return chatsIn(sessions)
    .filter(isLive)
    .sort(latestFirst(lastWritten))
    .slice(0, count);
}

/** The background runs' groups, by when each last did something. */
export function groupRuns(sessions: Record<string, ChatSession>): Groups {
  return grouped(
    Object.values(sessions)
      .filter((c) => c.run)
      .sort(latestFirst((c) => c.lastActivityAt)),
  );
}
