// One message of a chat, with its menu: Reply where the chat can be written
// in, Copy text, and the owner's reaction to an agent's message.

import type { ReactNode } from 'react';
import type { TranscriptItem } from '../../data/chat/model';
import { excerpt } from '../../data/chat/quote';
import { notSaved, reactionTo, useReactions, type MessageName } from '../../data/chat/reactions';
import { useChat } from '../../data/chat/store';
import { MessageActions } from './MessageActions';
import { saidIn } from './said';

type Message = Extract<TranscriptItem, { kind: 'input' | 'steer' | 'content' }>;

export function ChatMessage({
  session,
  item,
  canReply,
  children,
}: {
  session: string;
  item: Message;
  /** There is a composer that takes it. */
  canReply: boolean;
  children: ReactNode;
}) {
  const setReply = useChat((s) => s.setReply);
  const name: MessageName = { turn: item.turn, at: item.key };
  const current = useReactions((s) => reactionTo(s.chats[session], name));
  const failed = useReactions((s) => notSaved(s.chats[session], name));
  const unavailable = useReactions((s) => s.chats[session]?.read === 'failed');
  const react = useReactions((s) => s.react);
  const load = useReactions((s) => s.load);
  const said = saidIn(item);
  // Nothing to reply to, copy or react to.
  if (!said) return children;
  const { author, text } = said;
  return (
    <MessageActions
      name={item.key}
      text={text}
      at={item.at}
      user={author !== 'agent'}
      onReply={canReply ? () => setReply(session, { author, text: excerpt(text) }) : undefined}
      reaction={
        author === 'agent'
          ? {
              current,
              failed,
              unavailable,
              onReact: (reaction) => void react(session, name, reaction),
              onRetry: () => void load(session),
            }
          : undefined
      }
    >
      {children}
    </MessageActions>
  );
}
