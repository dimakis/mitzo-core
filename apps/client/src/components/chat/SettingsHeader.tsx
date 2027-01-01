// The header of a chat and of a new one, from today's
// components/WorkspaceControls.tsx: back, the name with a line under it,
// "Settings", and the panel that opens under it.

import { useCallback, useId, useRef, type ReactNode } from 'react';
import { Link } from 'react-router-dom';
import { Icon } from './Icon';
import { useDismiss } from './useDismiss';

/** The panel's first row: its title, a way back from a page of it, and close. */
export function SettingsPanelHead({
  title,
  onBack,
  onClose,
}: {
  title: string;
  onBack?: () => void;
  onClose: () => void;
}) {
  return (
    <div className="agent-settings-header">
      {onBack && (
        <button
          type="button"
          className="quick-settings-back"
          aria-label="Back to chat settings"
          onClick={onBack}
        >
          <Icon name="back" />
        </button>
      )}
      <strong>{title}</strong>
      <button type="button" aria-label="Close chat settings" onClick={onClose}>
        <Icon name="close" />
      </button>
    </div>
  );
}

export function SettingsHeader({
  heading,
  title,
  detail,
  open,
  onOpen,
  settings,
  outcomes,
  trailing,
}: {
  /** The page's heading, for a screen reader. */
  heading: string;
  title: string;
  detail?: string;
  open: boolean;
  /** Stable, or the panel's listeners are put back at every render. */
  onOpen: (open: boolean) => void;
  /** The panel's inside, given what closes it. Absent: nothing can be set. */
  settings?: (close: () => void) => ReactNode;
  /** What became of a change, under the header while the panel is closed. */
  outcomes?: ReactNode;
  trailing?: ReactNode;
}) {
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const dismiss = useCallback(() => onOpen(false), [onOpen]);
  useDismiss(open, trigger, panel, dismiss);
  const close = () => {
    dismiss();
    trigger.current?.focus({ preventScroll: true });
  };
  return (
    <header className="workspace-controls workspace-controls--navigation workspace-controls--compact">
      <div className="workspace-controls-heading">
        <Link className="chat-top-action header-action" aria-label="Back to chats" to="/chats">
          <Icon name="back" />
        </Link>
        <div className="workspace-controls-context">
          <h1 className="sr-only">{heading}</h1>
          <strong className="workspace-controls-profile">{title}</strong>
          {detail && <span>{detail}</span>}
        </div>
        {settings && (
          <button
            ref={trigger}
            type="button"
            className="workspace-controls-toggle header-action"
            aria-label="Chat settings"
            aria-expanded={open}
            aria-controls={id}
            onClick={() => onOpen(!open)}
          >
            <Icon name="settings" />
            <span className="workspace-controls-label">Settings</span>
          </button>
        )}
        {trailing}
      </div>
      {open && settings ? (
        <div
          id={id}
          ref={panel}
          className="workspace-controls-settings"
          role="region"
          aria-label="Chat settings"
        >
          {settings(close)}
        </div>
      ) : (
        outcomes
      )}
    </header>
  );
}
