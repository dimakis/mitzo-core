// An open chat's header: its name with its state and mode under it,
// "Settings", and a new chat. Settings hold what the kernel lets the owner
// change in a chat, its mode and closing it, and what it was told when it
// opened (ChatKnowledge.tsx). The account and model are chosen
// when a chat is opened (NewChat.tsx); the kernel does not change them after.

import { useCallback, useState } from 'react';
import { Link } from 'react-router-dom';
import { chatStateText } from '../../data/chat/describe';
import type { ChatSession } from '../../data/chat/model';
import { actionKey } from '../../data/chat/store';
import { ActionOutcome } from './ActionOutcome';
import { ChatKnowledge } from './ChatKnowledge';
import { CloseChat } from './CloseChat';
import { Icon } from './Icon';
import { MODE_NAMES, ModeControl, takesModeChange } from './ModeControl';
import { SettingsHeader, SettingsPanelHead } from './SettingsHeader';

export function ChatHeader({
  session,
  name,
  chat,
}: {
  session: string;
  name: string;
  chat: ChatSession | undefined;
}) {
  // The settings opened belong to their chat: this page stays mounted when the
  // route moves to another chat, which must not inherit an open question.
  const [openFor, setOpenFor] = useState<string | null>(null);
  const onOpen = useCallback((open: boolean) => setOpenFor(open ? session : null), [session]);

  // What became of a change: in the settings while they are open, else under the header.
  const outcomes = (
    <>
      <ActionOutcome actionKey={actionKey.mode(session)} className="chat-status-message" />
      <ActionOutcome actionKey={actionKey.close(session)} className="chat-status-message" />
    </>
  );

  return (
    <SettingsHeader
      heading="Conversation"
      title={name}
      detail={chat && `${chatStateText(chat)} · ${MODE_NAMES[chat.view.mode]}`}
      open={chat !== undefined && openFor === session}
      onOpen={onOpen}
      settings={
        chat
          ? (close) => (
              <>
                <SettingsPanelHead title="Chat settings" onClose={close} />
                <div className="workspace-controls-content">
                  {/* A closed chat can change nothing. */}
                  {takesModeChange(chat.view.state) && (
                    <section className="chat-settings-group">
                      <h3>Permission mode</h3>
                      <ModeControl session={session} mode={chat.view.mode} />
                    </section>
                  )}
                  <ChatKnowledge session={session} digest={chat.instructions} />
                  <CloseChat session={session} state={chat.view.state} />
                  {outcomes}
                </div>
              </>
            )
          : undefined
      }
      outcomes={outcomes}
      trailing={
        <Link className="chat-top-action header-action" aria-label="New chat" to="/new">
          <Icon name="edit" />
        </Link>
      }
    />
  );
}
