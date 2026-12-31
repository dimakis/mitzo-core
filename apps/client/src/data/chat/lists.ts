// The two lists of sessions: the owner's chats, and the background runs of
// services (docs/app.md sections 4.4 and 4.8). Every session is in exactly
// one of them: a run is what the gateway says is one, and the rest are chats.

import { needsOwner } from './describe';
import type { ChatSession } from './model';

const ENDED = new Set(['closed', 'abandoned']);

/** When the owner last wrote to a chat, else its latest event this device saw; 0 if neither. */
export function lastWritten(c: ChatSession): number {
  return c.lastOwnerInputAt || c.lastAt;
}

export interface Groups {
  needsYou: ChatSession[];
  others: ChatSession[];
  closed: ChatSession[];
}

/** Those that need the owner, the rest, and the ended, each by `at` and then the newest session first. */
function group(all: ChatSession[], at: (c: ChatSession) => number): Groups {
  const order = (a: ChatSession, b: ChatSession) =>
    at(b) - at(a) || Number(b.view.session) - Number(a.view.session);
  const live = all.filter((c) => !ENDED.has(c.view.state));
  return {
    needsYou: live.filter(needsOwner).sort(order),
    others: live.filter((c) => !needsOwner(c)).sort(order),
    closed: all.filter((c) => ENDED.has(c.view.state)).sort(order),
  };
}

/** The chat list's groups, by when the owner last wrote. */
export function groupChats(sessions: Record<string, ChatSession>): Groups {
  return group(
    Object.values(sessions).filter((c) => !c.run),
    (c) => c.lastOwnerInputAt,
  );
}

/** The background runs' groups, by when each last did something. */
export function groupRuns(sessions: Record<string, ChatSession>): Groups {
  return group(
    Object.values(sessions).filter((c) => c.run),
    (c) => c.lastActivityAt,
  );
}
