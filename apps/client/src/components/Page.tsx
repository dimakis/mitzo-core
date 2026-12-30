// The frame every page but a chat shares: the header, and what scrolls under it.

import type { ReactNode } from 'react';
import { Link } from 'react-router-dom';
import { streamText } from '../data/chat/describe';
import { useChat } from '../data/chat/store';
import { describeRefusal } from '../data/refusals';
import { useSession } from '../data/store';
import { Icon } from './chat/Icon';
import { MitzoBrand } from './shell';
import '../styles/chat-shared.css';
import '../styles/chat-list.css';

export function Page({
  title,
  fromMore = false,
  actions,
  className,
  children,
}: {
  title: string;
  /** It is reached from More, and goes back there. */
  fromMore?: boolean;
  actions?: ReactNode;
  className?: string;
  children: ReactNode;
}) {
  return (
    <div
      className={`session-list-page workspace-page conversation-library${className ? ` ${className}` : ''}`}
    >
      <header className="session-list-header">
        <div className="session-list-header-title">
          {fromMore ? (
            <Link className="header-action" aria-label="Back to more" to="/more">
              <Icon name="back" />
            </Link>
          ) : (
            <MitzoBrand />
          )}
          <h1>{title}</h1>
        </div>
        {actions && <div className="conversation-header-actions">{actions}</div>}
      </header>
      <div className="session-list-scroll">{children}</div>
    </div>
  );
}

/** Says when what a page lists may be behind: the stream, or else the kernel. */
export function ConnectionLine() {
  const stream = useChat((s) => s.stream);
  const kernel = useSession((s) => s.kernel);
  const line =
    streamText(stream) ??
    (kernel?.state === 'unreachable'
      ? describeRefusal({ source: 'gateway', code: kernel.code }).text
      : null);
  return line ? (
    <p className="chat-status-message" role="status">
      {line}
    </p>
  ) : null;
}
