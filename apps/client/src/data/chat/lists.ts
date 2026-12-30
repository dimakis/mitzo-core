// How the chats are listed (docs/app.md section 4.4): those that need the owner
// first, then the others, and the closed ones apart.

import { needsOwner } from './describe';
import type { ChatSession } from './model';

const ENDED = new Set(['closed', 'abandoned']);

/** The list's groups, in order. */
export function groupChats(sessions: Record<string, ChatSession>) {
  const all = Object.values(sessions);
  // By when the owner last wrote, then the newest session first.
  const byOwnerInput = (a: ChatSession, b: ChatSession) =>
    b.lastOwnerInputAt - a.lastOwnerInputAt || Number(b.view.session) - Number(a.view.session);
  const live = all.filter((c) => !ENDED.has(c.view.state));
  return {
    needsYou: live.filter(needsOwner).sort(byOwnerInput),
    others: live.filter((c) => !needsOwner(c)).sort(byOwnerInput),
    closed: all.filter((c) => ENDED.has(c.view.state)).sort(byOwnerInput),
  };
}
