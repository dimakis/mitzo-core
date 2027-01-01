// The order of the chat list, the page's and the one beside an open chat, from
// today's hooks/useSessionOrder.ts: by when each chat last did something. A
// chat that does something new moves up a moment later, not at once, and not
// while the list is held still: then the page says how many would move, and
// moves them when asked.

import { useCallback, useEffect, useRef, useState } from 'react';
import type { ChatSession } from '../../data/chat/model';

/** Chats that change together move together. */
const BATCH_MS = 600;
/** The least time between two moves. */
const BETWEEN_MOVES_MS = 2500;

/**
 * Its latest input or turn's end, as the gateway says; before its first input,
 * when it was opened, where this device knows it. 0 when neither is known.
 */
export const lastActive = (c: ChatSession) => c.lastActivityAt || c.openedAt;

const ranksOf = (chats: ChatSession[]) => chats.map((c) => [c.view.session, lastActive(c)] as const);

export function useChatOrder(chats: ChatSession[], held: boolean) {
  const [ranks, setRanks] = useState<ReadonlyMap<string, number>>(() => new Map(ranksOf(chats)));
  const latest = useRef(chats);
  const movedAt = useRef(0);
  useEffect(() => {
    latest.current = chats;
  }, [chats]);

  // A chat seen for the first time takes its place at once. While the list is
  // held it waits below the others, and is one of those that would move.
  const added = chats.filter((c) => !ranks.has(c.view.session));
  if (added.length > 0 && (!held || ranks.size === 0)) {
    setRanks(new Map([...ranks, ...ranksOf(added)]));
  }

  const rank = (c: ChatSession) => ranks.get(c.view.session) ?? -1;
  /** It did something since the list was put in order. */
  const isBehind = (c: ChatSession) => lastActive(c) > rank(c);

  const showLatest = useCallback(() => {
    movedAt.current = Date.now();
    setRanks(new Map(ranksOf(latest.current)));
  }, []);

  const waiting = !held && chats.some(isBehind);
  useEffect(() => {
    if (!waiting) return;
    const wait = Math.max(BATCH_MS, movedAt.current + BETWEEN_MOVES_MS - Date.now());
    const timer = setTimeout(showLatest, wait);
    return () => clearTimeout(timer);
  }, [waiting, showLatest]);

  const ordered = [...chats].sort(
    (a, b) => rank(b) - rank(a) || Number(b.view.session) - Number(a.view.session),
  );
  return { ordered, isBehind, showLatest };
}
