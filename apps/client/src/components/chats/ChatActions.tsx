// What can be done with a chat in the list, from today's
// components/SessionActions.tsx and SessionContextMenu.tsx: in a wide window a
// menu where it was asked for, and on a phone under the chat's preview.

import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent } from 'react';
import { createPortal } from 'react-dom';
import { copyToClipboard } from '../chat/clipboard';
import { Icon } from '../chat/Icon';
import type { ActionsAt } from './ChatRow';

export function ChatActions({
  session,
  onOpen,
  onDetails,
  menu = false,
}: {
  session: string;
  onOpen: () => void;
  onDetails?: () => void;
  /** Its buttons are a menu's items. */
  menu?: boolean;
}) {
  const [copied, setCopied] = useState('');
  const role = menu ? 'menuitem' : undefined;
  return (
    <div className="session-actions">
      <button type="button" role={role} onClick={onOpen}>
        <Icon name="chats" />
        Open conversation
      </button>
      <button
        type="button"
        role={role}
        onClick={async () =>
          setCopied(
            (await copyToClipboard(session)) ? 'Session ID copied' : 'Couldn’t copy session ID.',
          )
        }
      >
        <Icon name="copy" />
        Copy session ID
      </button>
      {onDetails && (
        <button type="button" role={role} onClick={onDetails}>
          <Icon name="file" />
          Session details
        </button>
      )}
      {copied && <p role="status">{copied}</p>}
    </div>
  );
}

const MARGIN_PX = 8;

export function ChatMenu({
  session,
  at,
  onClose,
  onOpen,
  onDetails,
}: {
  session: string;
  at: ActionsAt;
  onClose: () => void;
  onOpen: () => void;
  onDetails: () => void;
}) {
  const menu = useRef<HTMLDivElement>(null);
  const items = () => [...(menu.current?.querySelectorAll('button') ?? [])];

  // Placed before paint, inside the window. The focus goes back before a dialog
  // the menu opened takes it, so closing that dialog gives it back too.
  useLayoutEffect(() => {
    const el = menu.current!;
    const inside = (wanted: number, room: number) =>
      `${Math.max(MARGIN_PX, Math.min(wanted, room - MARGIN_PX))}px`;
    el.style.left = inside(at.x, window.innerWidth - el.offsetWidth);
    el.style.top = inside(at.y, window.innerHeight - el.offsetHeight);
    items()[0]?.focus();
    return () => {
      if (at.trigger.isConnected) at.trigger.focus({ preventScroll: true });
    };
  }, [at]);

  useEffect(() => {
    const outside = (e: PointerEvent) => {
      if (e.target instanceof Node && !menu.current?.contains(e.target)) onClose();
    };
    document.addEventListener('pointerdown', outside);
    window.addEventListener('resize', onClose);
    return () => {
      document.removeEventListener('pointerdown', outside);
      window.removeEventListener('resize', onClose);
    };
  }, [onClose]);

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === 'Escape' || e.key === 'Tab') {
      e.preventDefault();
      onClose();
      return;
    }
    const all = items();
    const here = all.indexOf(document.activeElement as HTMLButtonElement);
    const next = {
      ArrowDown: (here + 1) % all.length,
      ArrowUp: (here - 1 + all.length) % all.length,
      Home: 0,
      End: all.length - 1,
    }[e.key];
    if (next === undefined) return;
    e.preventDefault();
    all[next]?.focus();
  };

  return createPortal(
    <div
      ref={menu}
      role="menu"
      aria-label="Session actions"
      className="session-context-menu"
      onContextMenu={(e) => e.preventDefault()}
      onKeyDown={onKeyDown}
    >
      <ChatActions session={session} onOpen={onOpen} onDetails={onDetails} menu />
    </div>,
    document.body,
  );
}
