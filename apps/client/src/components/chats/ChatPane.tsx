// The chat shown beside the list in a wide window, from today's
// components/ResizableSessionLayout.tsx and SessionInspector.tsx.

import { useRef } from 'react';
import { Link } from 'react-router-dom';
import { chatName, type ChatSession } from '../../data/chat/model';
import { Icon } from '../chat/Icon';
import { ResizeDivider } from '../desktop/ResizeDivider';
import { useLayoutPreference } from '../desktop/useLayoutPreference';
import { SessionStatus } from '../SessionStatus';
import { ChatFacts, LastActivity } from './ChatFacts';
import type { ActionsAt } from './ChatRow';
import { LastMessages } from './LastMessages';
import { lastActive } from './useChatOrder';

/** The pane's width, in parts of a hundred of the page's. */
const WIDTH = { min: 26, max: 52, default: 36 };

function decodeWidth(raw: string): number {
  const value = Number(raw);
  if (!Number.isFinite(value) || value <= 0) throw new Error('InvalidLayoutPreference');
  return Math.max(WIDTH.min, Math.min(WIDTH.max, value));
}

export function ChatPane({
  chat,
  now,
  onActions,
}: {
  chat: ChatSession;
  now: number;
  onActions: (session: string, at: ActionsAt) => void;
}) {
  const pane = useRef<HTMLElement>(null);
  const [width, setWidth, kept] = useLayoutPreference(
    'mitzo-session-preview-width',
    WIDTH.default,
    decodeWidth,
  );
  const session = chat.view.session;
  return (
    <>
      <ResizeDivider
        label="Resize conversation preview"
        className="session-preview-divider"
        value={width}
        min={WIDTH.min}
        max={WIDTH.max}
        step={2}
        unit="%"
        direction={-1}
        pixelsToValue={(pixels) => {
          const page = pane.current?.parentElement?.getBoundingClientRect().width;
          return page ? (pixels / page) * 100 : 0;
        }}
        onChange={setWidth}
        onReset={() => setWidth(WIDTH.default)}
      />
      <aside
        ref={pane}
        className="session-inspector"
        aria-label="Conversation preview"
        style={{ flexBasis: `${width}%` }}
      >
        {!kept && (
          <p role="status" className="layout-storage-notice">
            Layout changes apply for this tab; browser storage is unavailable.
          </p>
        )}
        <header>
          <h2>Conversation preview</h2>
          <button
            type="button"
            className="session-action-trigger"
            aria-label="Conversation actions"
            onClick={(e) => {
              const { right, bottom } = e.currentTarget.getBoundingClientRect();
              onActions(session, { trigger: e.currentTarget, x: right, y: bottom });
            }}
          >
            <Icon name="more" size={16} />
          </button>
        </header>
        <h3>{chatName(chat)}</h3>
        <SessionStatus chat={chat} now={now} at={lastActive(chat)} label="Updated" />
        <LastActivity chat={chat} now={now} />
        <div className="session-history">
          <LastMessages key={session} chat={chat} />
        </div>
        <Link className="session-open-conversation" to={`/chats/${encodeURIComponent(session)}`}>
          Open conversation <Icon name="forward" size={16} />
        </Link>
        <details className="session-inspector-details">
          <summary>Session details</summary>
          <ChatFacts chat={chat} />
        </details>
      </aside>
    </>
  );
}
