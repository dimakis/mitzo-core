// The composer's frame, a chat's and a room's: the status rail, the text
// field that grows with its text, and the row of buttons under it. What the
// buttons do is the caller's.

import { useLayoutEffect, useRef, type KeyboardEvent, type MouseEvent, type ReactNode } from 'react';

/** Enter sends on a device with a keyboard; on a phone it is a new line. */
function enterSends(): boolean {
  return typeof window.matchMedia === 'function' && window.matchMedia('(pointer: fine)').matches;
}

/** The field grows with its text up to this, then scrolls (today's ChatInput). */
const FIELD_MAX_PX = 160;

export function ComposerFrame({
  summary,
  warning,
  running,
  aside,
  notes,
  label,
  placeholder,
  text,
  onText,
  onSubmit,
  disabled,
  tools,
  picker,
  children,
}: {
  /** The state in the status rail. */
  summary: string;
  warning: boolean;
  running: boolean;
  /** At the end of the status rail. */
  aside?: ReactNode;
  /** Lines between the rail and the field. */
  notes?: ReactNode;
  label: string;
  placeholder: string;
  text: string;
  onText(text: string): void;
  /** Enter, on a device with a keyboard. */
  onSubmit(): void;
  disabled?: boolean;
  /** Controls at the start of the button row. */
  tools?: ReactNode;
  /** A row under the buttons. */
  picker?: ReactNode;
  /** The buttons at its end. */
  children: ReactNode;
}) {
  const field = useRef<HTMLTextAreaElement>(null);
  // Before paint: a message sent or taken back never shows at the old height.
  useLayoutEffect(() => {
    const el = field.current;
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = `${Math.min(el.scrollHeight, FIELD_MAX_PX)}px`;
  }, [text]);

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing && enterSends()) {
      e.preventDefault();
      onSubmit();
    }
  };

  // The field keeps the focus when a button here is pressed. On a phone, losing
  // it closes the keyboard and brings the tab bar back (nav.css), which moves
  // the button from under the finger before the tap is done.
  const keepFocus = (e: MouseEvent) => {
    if (e.target !== field.current) e.preventDefault();
  };

  return (
    <div className="chat-input chat-input--compact" onMouseDown={keepFocus}>
      <div
        className="composer-status"
        role="region"
        aria-label="Conversation status"
        data-tone={warning ? 'warning' : 'normal'}
      >
        {running ? (
          <span className="session-activity-bars" aria-hidden="true">
            <i />
            <i />
            <i />
          </span>
        ) : (
          <span className="composer-status-dot" aria-hidden="true" />
        )}
        <span className="composer-status-summary" role="status">
          {summary}
        </span>
        {aside}
      </div>
      {notes}
      <div className="chat-input-row">
        <textarea
          ref={field}
          className="chat-input-field"
          aria-label={label}
          placeholder={placeholder}
          rows={1}
          value={text}
          disabled={disabled}
          onChange={(e) => onText(e.target.value)}
          onKeyDown={onKeyDown}
        />
        <div className="composer-toolbar">
          {tools}
          <div className="composer-actions">{children}</div>
        </div>
        {picker}
      </div>
    </div>
  );
}
