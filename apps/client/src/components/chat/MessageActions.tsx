// A message's menu, from today's components/MessageActions.tsx: behind ⋯ in
// the message's footer, and on a right-click. A swipe to the right replies.
// It knows no store, so a chat and a room can both use it. What it has no use
// for in one place is left out there, never disabled.

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from 'react';
import { createPortal } from 'react-dom';
import { REACTIONS } from '../../data/chat/reactions';
import { useCopy } from './CopyButton';
import { Icon, type IconName } from './Icon';
import { fullDate } from './MessageTime';
import { ReactionPicker, type ReactionPickerProps } from './ReactionPicker';
import { useDismiss } from './useDismiss';
import '../../styles/message-actions.css';

/** A swipe is shorter than this, longer than this to the right, and about level. */
const SWIPE_MAX_MS = 500;
const SWIPE_MIN_PX = 64;
const SWIPE_LEVEL_PX = 32;

/** What answers a tap, a swipe or a right-click itself. */
const INTERACTIVE = 'button, a, input, textarea, select, pre, code, table';
const interactive = (target: EventTarget) =>
  target instanceof Element && target.closest(INTERACTIVE) !== null;

const textSelected = () => window.getSelection()?.isCollapsed === false;

const MenuButton = createContext<ReactNode>(null);

/** The ⋯ button of the message around this one's place, or null without a menu. */
export const useMenuButton = () => useContext(MenuButton);

export interface MenuAction {
  icon: IconName;
  label: string;
  run(): void;
}

export function MessageActions({
  name,
  text,
  at,
  user,
  first = [],
  onReply,
  reaction,
  children,
}: {
  /** The message's own, so that it can be found on the page. */
  name: string;
  /** What "Copy text" copies. */
  text: string;
  at: number;
  /** The owner's message, at the other side. */
  user?: boolean;
  /** Items before Reply. */
  first?: readonly MenuAction[];
  onReply?: () => void;
  /** On an agent's message. */
  reaction?: ReactionPickerProps;
  children: ReactNode;
}) {
  const message = useRef<HTMLDivElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  /** The button that opened it; none after a right-click. */
  const trigger = useRef<HTMLButtonElement>(null);
  const press = useRef<{ x: number; y: number; at: number } | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const { copied, copy } = useCopy(text);

  const close = useCallback(() => setMenu(null), []);
  useDismiss(menu !== null, trigger, panel, close);
  const closeAndReturn = () => {
    close();
    (trigger.current ?? message.current)?.focus({ preventScroll: true });
  };

  // The text being selected wins over the menu.
  const open = menu !== null;
  useEffect(() => {
    if (!open) return;
    const selected = () => {
      if (textSelected()) close();
    };
    document.addEventListener('selectionchange', selected);
    return () => document.removeEventListener('selectionchange', selected);
  }, [open, close]);

  useLayoutEffect(() => {
    const el = panel.current;
    if (!menu || !el) return;
    // Inside the window, also when a reaction's details make it taller.
    const place = () => {
      el.style.left = `${Math.max(8, Math.min(menu.x, innerWidth - el.offsetWidth - 8))}px`;
      el.style.top = `${Math.max(8, Math.min(menu.y, innerHeight - el.offsetHeight - 8))}px`;
    };
    place();
    // On an item and not on a reaction: Enter must never give one by habit.
    el.querySelector<HTMLElement>('[role="menuitem"]')?.focus({ preventScroll: true });
    if (typeof ResizeObserver === 'undefined') return;
    const resized = new ResizeObserver(place);
    resized.observe(el);
    return () => resized.disconnect();
  }, [menu]);

  const onMenuKeyDown = (e: KeyboardEvent) => {
    const all = (selector: string) => [...(panel.current?.querySelectorAll<HTMLElement>(selector) ?? [])];
    if (e.key === 'Escape') {
      e.preventDefault();
      closeAndReturn();
    } else if (e.key === 'Tab') {
      // Through the reactions, then to the items, which are one stop. Past
      // either end it closes.
      const items = all('[role="menuitem"]');
      const reactions = all('button, input').filter((stop) => !items.includes(stop));
      const onItem = items.includes(e.target as HTMLElement);
      if (!onItem && e.target !== (e.shiftKey ? reactions[0] : reactions.at(-1))) return;
      e.preventDefault();
      const next = e.shiftKey ? onItem && reactions.at(-1) : !onItem && items[0];
      if (next) next.focus();
      else closeAndReturn();
    } else if (!(e.target instanceof HTMLInputElement)) {
      const items = all('[role="menuitem"]');
      const now = items.indexOf(document.activeElement as HTMLElement);
      const next = {
        Home: 0,
        End: items.length - 1,
        ArrowDown: (now + 1) % items.length,
        ArrowUp: (Math.max(now, 0) - 1 + items.length) % items.length,
      }[e.key];
      if (next === undefined) return;
      e.preventDefault();
      items[next].focus();
    }
  };

  const item = ({ icon, label, run }: MenuAction) => (
    <button
      key={label}
      type="button"
      role="menuitem"
      tabIndex={-1}
      onClick={() => {
        close();
        run();
      }}
    >
      <Icon name={icon} size={16} />
      {label}
    </button>
  );

  const reacted = REACTIONS.find((r) => r.level === reaction?.current?.level);
  return (
    <>
      <div
        ref={message}
        className={`message-actions-target${user ? ' message-actions-target--user' : ''}`}
        data-message={name}
        tabIndex={-1}
        onContextMenu={(e) => {
          // A touch held down selects text, as everywhere else.
          const { pointerType } = e.nativeEvent as PointerEvent;
          if (pointerType === 'touch' || pointerType === 'pen') return;
          if (interactive(e.target) || textSelected()) return;
          e.preventDefault();
          trigger.current = null;
          setMenu({ x: e.clientX, y: e.clientY });
        }}
        onPointerDown={(e) => {
          press.current =
            onReply && e.pointerType === 'touch' && e.isPrimary && !interactive(e.target) && !textSelected()
              ? { x: e.clientX, y: e.clientY, at: performance.now() }
              : null;
        }}
        onPointerCancel={() => {
          press.current = null;
        }}
        onPointerUp={(e) => {
          const from = press.current;
          press.current = null;
          if (!from || textSelected() || performance.now() - from.at >= SWIPE_MAX_MS) return;
          const level = Math.abs(e.clientY - from.y) < SWIPE_LEVEL_PX;
          if (level && e.clientX - from.x > SWIPE_MIN_PX) onReply?.();
        }}
      >
        <MenuButton.Provider
          value={
            <button
              type="button"
              className="message-actions-trigger"
              aria-label={reacted ? `Message actions, reacted ${reacted.label}` : 'Message actions'}
              aria-haspopup="menu"
              aria-expanded={open}
              onClick={(e) => {
                trigger.current = e.currentTarget;
                const { left, bottom } = e.currentTarget.getBoundingClientRect();
                setMenu((m) => (m ? null : { x: left, y: bottom }));
              }}
            >
              {reacted && (
                <span className="message-reaction-badge" aria-hidden="true">
                  {reacted.emoji}
                </span>
              )}
              <Icon name="more" size={16} />
            </button>
          }
        >
          {children}
        </MenuButton.Provider>
      </div>
      {menu &&
        createPortal(
          <div ref={panel} className="message-actions-menu" onKeyDown={onMenuKeyDown}>
            {at > 0 && (
              <time className="message-actions-date" dateTime={new Date(at).toISOString()}>
                {fullDate(at)}
              </time>
            )}
            {reaction && <ReactionPicker {...reaction} />}
            <div className="message-actions-items" role="menu" aria-label="Message actions">
              {first.map(item)}
              {onReply && item({ icon: 'back', label: 'Reply', run: onReply })}
              {/* It stays open, to say that it was copied. */}
              <button type="button" role="menuitem" tabIndex={-1} onClick={() => void copy()}>
                <Icon name={copied === 'copied' ? 'check' : copied === 'failed' ? 'error' : 'copy'} size={16} />
                <span role="status">
                  {copied === 'copied' ? 'Copied' : copied === 'failed' ? 'Could not copy' : 'Copy text'}
                </span>
              </button>
            </div>
          </div>,
          document.body,
        )}
    </>
  );
}
