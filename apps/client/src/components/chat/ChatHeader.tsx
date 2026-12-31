// The chat's header, from today's components/WorkspaceControls.tsx: back, the
// chat's name with its state and mode under it, "Settings", and a new chat.
// Settings hold what the kernel lets the owner change in a chat: its mode and
// closing it. The account, model, thinking and agent settings are not here:
// the kernel has none for an open chat.

import { useCallback, useId, useRef, useState } from 'react';
import { Link } from 'react-router-dom';
import { chatStateText } from '../../data/chat/describe';
import type { ChatSession } from '../../data/chat/model';
import { actionKey } from '../../data/chat/store';
import { ActionOutcome } from './ActionOutcome';
import { CloseChat, takesClose } from './CloseChat';
import { Icon } from './Icon';
import { MODE_NAMES, ModeControl, takesModeChange } from './ModeControl';
import { useDismiss } from './useDismiss';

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
  const state = chat?.view.state;
  // A closed chat can change nothing, so it offers nothing.
  const hasSettings = state !== undefined && (takesModeChange(state) || takesClose(state));
  const open = hasSettings && openFor === session;
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);

  const dismiss = useCallback(() => setOpenFor(null), []);
  const close = () => {
    dismiss();
    trigger.current?.focus({ preventScroll: true });
  };

  useDismiss(open, trigger, panel, dismiss);

  // What became of a change: in the settings while they are open, else under the header.
  const outcomes = (
    <>
      <ActionOutcome actionKey={actionKey.mode(session)} className="chat-status-message" />
      <ActionOutcome actionKey={actionKey.close(session)} className="chat-status-message" />
    </>
  );

  return (
    <header className="workspace-controls workspace-controls--navigation workspace-controls--compact">
      <div className="workspace-controls-heading">
        <Link className="chat-top-action header-action" aria-label="Back to chats" to="/chats">
          <Icon name="back" />
        </Link>
        <div className="workspace-controls-context">
          <h1 className="sr-only">Conversation</h1>
          <strong className="workspace-controls-profile">{name}</strong>
          {chat && (
            <span>
              {chatStateText(chat)} · {MODE_NAMES[chat.view.mode]}
            </span>
          )}
        </div>
        {hasSettings && (
          <button
            ref={trigger}
            type="button"
            className="workspace-controls-toggle header-action"
            aria-label="Chat settings"
            aria-expanded={open}
            aria-controls={id}
            onClick={() => setOpenFor(open ? null : session)}
          >
            <Icon name="settings" />
            <span className="workspace-controls-label">Settings</span>
          </button>
        )}
        <Link className="chat-top-action header-action" aria-label="New chat" to="/new">
          <Icon name="edit" />
        </Link>
      </div>
      {open && chat ? (
        <div
          id={id}
          ref={panel}
          className="workspace-controls-settings"
          role="region"
          aria-label="Chat settings"
        >
          <div className="agent-settings-header">
            <strong>Chat settings</strong>
            <button type="button" aria-label="Close chat settings" onClick={close}>
              <Icon name="close" />
            </button>
          </div>
          <div className="workspace-controls-content">
            <section className="chat-settings-group">
              <h3>Permission mode</h3>
              <ModeControl session={session} mode={chat.view.mode} />
            </section>
            <CloseChat session={session} state={chat.view.state} />
            {outcomes}
          </div>
        </div>
      ) : (
        outcomes
      )}
    </header>
  );
}
