// A quiet line between messages: what happened, with nothing to answer.

import type { ReactNode } from 'react';
import { Icon, type IconName } from './Icon';

export function StatusLine({
  text,
  error,
  icon = error ? 'error' : 'clock',
  children,
}: {
  text: string;
  error?: boolean;
  icon?: IconName;
  /** A link or a button after the text. */
  children?: ReactNode;
}) {
  return (
    <div className={`chat-status-message${error ? ' chat-status-message--error' : ''}`} role="note">
      <Icon name={icon} size={16} />
      <span>{text}</span>
      {children}
    </div>
  );
}
