// What the gateway says of a chat, where today's session details have its
// repository, branch and tokens, which it does not say.

import { budgetText, relativeTime } from '../../data/chat/describe';
import type { ChatSession } from '../../data/chat/model';
import { MODE_NAMES } from '../chat/ModeControl';

export function ChatFacts({ chat }: { chat: ChatSession }) {
  const { session, mode } = chat.view;
  return (
    <dl className="session-details-grid">
      <dt>Mode</dt>
      <dd>{MODE_NAMES[mode]}</dd>
      <dt>Budget</dt>
      <dd>{budgetText(chat.view)}</dd>
      <dt>Session ID</dt>
      <dd>{session}</dd>
    </dl>
  );
}

export function LastActivity({ chat, now }: { chat: ChatSession; now: number }) {
  if (!chat.lastActivityAt) return null;
  return (
    <dl className="session-activity-details">
      <dt>Last activity</dt>
      <dd>{relativeTime(chat.lastActivityAt, now)}</dd>
    </dl>
  );
}
