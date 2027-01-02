// The frame every page but a chat shares, from today's MobileShell.tsx and
// WorkspacePageHeading.tsx: a phone's masthead, the page's heading, and the page.

import type { ReactNode } from 'react';
import { Link, useLocation } from 'react-router-dom';
import { streamText } from '../data/chat/describe';
import { useChat } from '../data/chat/store';
import { describeRefusal } from '../data/refusals';
import { useSession } from '../data/store';
import { Icon } from './chat/Icon';
import { MitzoBrand } from './shell';
import '../styles/chat-shared.css';
import '../styles/page.css';

/** Focuses the chat list's search within the tap, when that page is shown already. */
const focusSearch = () => document.getElementById('conversation-search')?.focus();

/**
 * A phone's masthead over a page: the brand, and on every page but Today the
 * way to the chat list's search. In a wide window the rail has the brand.
 */
export function Masthead({ children }: { children: ReactNode }) {
  const { pathname } = useLocation();
  return (
    <div className="workspace-frame">
      <header className="workspace-masthead">
        <MitzoBrand />
        {pathname !== '/' && (
          <Link
            to="/chats#conversation-search"
            className="header-action"
            aria-label="Search chats"
            onClick={focusSearch}
          >
            <Icon name="search" />
          </Link>
        )}
      </header>
      {children}
    </div>
  );
}

export function Page({
  eyebrow,
  title,
  description,
  count = 0,
  actions,
  list = false,
  className,
  children,
}: {
  /** A line above the title. */
  eyebrow?: string;
  title: string;
  description?: string;
  /** How many of what it lists wait on the owner. */
  count?: number;
  actions?: ReactNode;
  /** A list keeps its heading in place and scrolls under it. */
  list?: boolean;
  className?: string;
  children: ReactNode;
}) {
  const classes = ['workspace-page', list && 'workspace-page--list', className];
  return (
    <Masthead>
      <main className={classes.filter(Boolean).join(' ')}>
        <header className="workspace-page-heading">
          {eyebrow && <p className="workspace-eyebrow">{eyebrow}</p>}
          <div className="workspace-title-row">
            <h1>
              {title}
              {count > 0 && <span className="workspace-count">{count}</span>}
            </h1>
            {actions && <div className="workspace-heading-actions">{actions}</div>}
          </div>
          {description && <p className="workspace-muted">{description}</p>}
        </header>
        <div className="workspace-page-body">{children}</div>
      </main>
    </Masthead>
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
