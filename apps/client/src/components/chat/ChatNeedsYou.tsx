// What this chat needs from the owner, in the chat itself (MVP 1 line 3.9;
// docs/app.md section 4.5): after a restart, an operation whose outcome is
// unknown with its Acknowledge, a recovery hold, a chat that could not be
// shown stopped with Retry and Abandon, and the rest of the kernel's rows.
// These are the Needs-you list's own items for this session, from the same
// store and with the same controls, so the chat and the list never disagree
// and nothing is sent again without the owner. A waiting approval is the
// approval card's, and is left out here.

import { useMemo } from 'react';
import { useNeedsYou } from '../../data/needs-you/store';
import { Item } from '../needs-you/Item';
import '../../styles/needs-you.css';

export function ChatNeedsYou({ session }: { session: string }) {
  const items = useNeedsYou((s) => s.view?.items);
  const mine = useMemo(
    () => (items ?? []).filter((i) => i.session === session && i.kind !== 'approval_waiting'),
    [items, session],
  );
  if (mine.length === 0) return null;
  // Times are as of this render; nothing ticks (FE-12).
  const now = Date.now();
  return (
    <section className="chat-needs-you" aria-label="Needs you in this chat">
      <ul className="needs-you-list">
        {mine.map((i) => (
          <Item key={i.id} item={i} now={now} opened={false} inChat />
        ))}
      </ul>
    </section>
  );
}
