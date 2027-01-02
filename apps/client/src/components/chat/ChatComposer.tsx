// The chat screen's composer, a new chat's and an open one's. It is one field
// through both: when the new chat opens, only what is around the field
// changes. A field that is replaced loses the focus, and an iPhone then closes
// its keyboard and does not open it again unasked.

import { memo } from 'react';
import { selectChat, useChat } from '../../data/chat/store';
import { useOpen } from '../../data/open/store';
import { useComposer } from './Composer';
import { ComposerFrame } from './ComposerFrame';
import type { FirstMessage } from './NewChat';
import { NEW_CHAT, useNewChatComposer } from './NewChatComposer';
import type { SettingsPage } from './NewChatSettings';

export const ChatComposer = memo(function ChatComposer({
  session,
  onFirst,
  onPage,
}: {
  /** Absent: a new chat. */
  session: string | undefined;
  /** Stable, as `onPage` is. */
  onFirst: (first: FirstMessage | null) => void;
  onPage: (page: SettingsPage) => void;
}) {
  // The chat opened from here a moment ago, before and after the page is its own.
  const opened = useOpen((s) => (s.attempt?.state === 'opened' ? s.attempt.session : undefined));
  const at = session ?? opened ?? NEW_CHAT;
  const open = useComposer(at);
  const fresh = useNewChatComposer(onFirst, onPage);
  const known = useChat((s) => session === undefined || selectChat(s, session) !== undefined);
  if (!known && session !== opened) return null;
  const props = session === undefined ? fresh : open;
  // What was written as the chat opened shows until it has moved to the chat.
  const text = at === opened ? open.text || fresh.text : props.text;
  return <ComposerFrame {...props} text={text} />;
});
