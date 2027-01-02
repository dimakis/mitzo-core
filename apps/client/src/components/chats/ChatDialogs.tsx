// The dialogs of the chat list, from today's components/SessionPreview.tsx (a
// phone's look at a chat without opening it, over its actions) and
// SessionDetailsDialog.tsx. The browser's own modal dialog keeps the focus in,
// closes on Escape, and gives the focus back.

import { useLayoutEffect, useRef, type MouseEvent, type SyntheticEvent } from 'react';
import { createPortal } from 'react-dom';
import { chatName, type ChatSession } from '../../data/chat/model';
import { Icon } from '../chat/Icon';
import { SessionStatus } from '../SessionStatus';
import { ChatActions } from './ChatActions';
import { ChatFacts, LastActivity } from './ChatFacts';
import { LastMessages } from './lazy';
import { lastActive } from './useChatOrder';

/** The properties of a dialog that is modal while it is shown. */
function useModal(onClose: () => void) {
  const ref = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    return () => dialog.close();
  }, []);
  return {
    ref,
    onClose,
    onCancel(e: SyntheticEvent) {
      e.preventDefault();
      onClose();
    },
    // The dialog itself is only hit outside its content.
    onClick(e: MouseEvent) {
      if (e.target === e.currentTarget) onClose();
    },
  };
}

export function ChatPeek({
  chat,
  now,
  onClose,
  onOpen,
}: {
  chat: ChatSession;
  now: number;
  onClose: () => void;
  onOpen: () => void;
}) {
  const modal = useModal(onClose);
  const name = chatName(chat);
  return createPortal(
    <dialog {...modal} className="session-preview" aria-label={`Preview ${name}`}>
      <div className="session-preview-stack">
        <section className="session-preview-card">
          <header className="session-preview-header">
            <div>
              <h2>{name}</h2>
              <SessionStatus chat={chat} now={now} at={lastActive(chat)} label="Updated" />
            </div>
            <button type="button" aria-label="Close preview" onClick={onClose}>
              <Icon name="close" size={16} />
            </button>
          </header>
          <div className="session-preview-messages">
            <LastActivity chat={chat} now={now} />
            <LastMessages chat={chat} />
          </div>
          <details className="session-preview-details">
            <summary>Session details</summary>
            <ChatFacts chat={chat} />
          </details>
        </section>
        <div className="session-preview-actions">
          <ChatActions session={chat.view.session} onOpen={onOpen} />
        </div>
      </div>
    </dialog>,
    document.body,
  );
}

export function ChatDetails({ chat, onClose }: { chat: ChatSession; onClose: () => void }) {
  const modal = useModal(onClose);
  return createPortal(
    <dialog {...modal} className="home-dialog" aria-label="Session details">
      <div className="home-dialog-content">
        <header>
          <h2>Session details</h2>
          <button type="button" className="header-action" aria-label="Close" onClick={onClose}>
            <Icon name="close" size={16} />
          </button>
        </header>
        <ChatFacts chat={chat} />
      </div>
    </dialog>,
    document.body,
  );
}
