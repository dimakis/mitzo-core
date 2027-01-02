// A row of the chat list, from today's pages/SessionList.tsx
// (SwipeableSession): the chat's name, its state and time, and its actions. A
// tap opens the chat; in a wide window a click shows it beside the list, and a
// double click or Enter opens it. A long press or a right click is the actions
// button. Swiping is not here: today it only shows Delete.

import { memo, useEffect, useRef, type MouseEvent, type TouchEvent } from 'react';
import { Link } from 'react-router-dom';
import { chatName, type ChatSession } from '../../data/chat/model';
import { Icon } from '../chat/Icon';
import { activity, SessionStatus } from '../SessionStatus';
import { lastActive } from './useChatOrder';

const HOLD_MS = 500;
/** A finger that moves further than this scrolls; it does not press. */
const SLIP_PX = 10;

/** Where the actions open, and what gets the focus back when they close. */
export interface ActionsAt {
  trigger: HTMLElement;
  x: number;
  y: number;
}

/** A long press, and the click it ends in, which is not a tap. */
function useLongPress(pressed: () => void) {
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const start = useRef({ x: 0, y: 0 });
  const held = useRef(false);
  const cancel = () => clearTimeout(timer.current);
  useEffect(() => () => clearTimeout(timer.current), []);
  return {
    cancel,
    handlers: {
      onTouchStart(e: TouchEvent) {
        cancel();
        held.current = false;
        if (e.touches.length !== 1) return;
        start.current = { x: e.touches[0].clientX, y: e.touches[0].clientY };
        timer.current = setTimeout(() => {
          held.current = true;
          pressed();
        }, HOLD_MS);
      },
      onTouchMove(e: TouchEvent) {
        const { clientX, clientY } = e.touches[0];
        if (Math.hypot(clientX - start.current.x, clientY - start.current.y) > SLIP_PX) cancel();
      },
      onTouchEnd: cancel,
      onTouchCancel: cancel,
      onClickCapture(e: MouseEvent) {
        if (!held.current) return;
        held.current = false;
        e.preventDefault();
        e.stopPropagation();
      },
    },
  };
}

export const ChatRow = memo(function ChatRow({
  chat,
  now,
  wide,
  selected,
  onPreview,
  onActions,
}: {
  chat: ChatSession;
  now: number;
  wide: boolean;
  /** It is the chat shown beside the list. */
  selected: boolean;
  onPreview: (session: string) => void;
  onActions: (session: string, at: ActionsAt) => void;
}) {
  const session = chat.view.session;
  const name = chatName(chat);
  const link = useRef<HTMLAnchorElement>(null);
  const actionsAt = (x: number, y: number) => {
    if (link.current) onActions(session, { trigger: link.current, x, y });
  };
  const press = useLongPress(() => {
    const row = link.current?.getBoundingClientRect();
    actionsAt(row?.left ?? 0, row?.bottom ?? 0);
  });
  return (
    <div className="session-item-wrapper" data-key={session}>
      <div
        className="session-item"
        data-activity={activity(chat)}
        data-selected={selected || undefined}
        {...press.handlers}
        onContextMenu={(e) => {
          e.preventDefault();
          press.cancel();
          actionsAt(e.clientX, e.clientY);
        }}
      >
        <div className="session-item-content">
          <Link
            ref={link}
            to={`/chats/${encodeURIComponent(session)}`}
            className="session-item-navigation"
            aria-label={`Open ${name}`}
            aria-current={selected || undefined}
            draggable={false}
            onFocus={() => wide && onPreview(session)}
            onClick={(e) => {
              // Enter counts no clicks, and the second of a double click is 2.
              if (!wide || e.detail !== 1 || e.metaKey || e.ctrlKey || e.shiftKey) return;
              e.preventDefault();
              onPreview(session);
            }}
          >
            <span className="session-item-summary">{name}</span>
            <SessionStatus chat={chat} now={now} at={lastActive(chat)} label="Updated" />
          </Link>
          <button
            type="button"
            className="session-action-trigger conversation-row-actions"
            aria-label={`Actions for ${name}`}
            onTouchStart={(e) => e.stopPropagation()}
            onClick={(e) => {
              const { right, bottom } = e.currentTarget.getBoundingClientRect();
              onActions(session, { trigger: e.currentTarget, x: right, y: bottom });
            }}
          >
            <Icon name="more" size={16} />
          </button>
        </div>
      </div>
    </div>
  );
});
