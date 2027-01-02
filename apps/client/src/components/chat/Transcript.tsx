// The transcript: the kernel's events for one session, laid out as today's
// components/ChatArea.tsx does: bubbles, tool calls gathered into activities,
// and quiet lines for the rest. Rows are memoised on their items, and the fold
// keeps an unchanged item's identity, so a new event renders only its own row
// (FE-05).

import { memo, useEffect, useLayoutEffect, useMemo, useRef } from 'react';
import {
  noticeText,
  steerNeedsOwner,
  steerSentence,
  turnEndText,
} from '../../data/chat/describe';
import type { TranscriptItem } from '../../data/chat/model';
import { messageOfCommand, sendAgainId, sendAgainIds } from '../../data/chat/outbox';
import { useReactions } from '../../data/chat/reactions';
import { selectChat, useChat } from '../../data/chat/store';
import { groupActivity } from './activity';
import { AgentActivity } from './AgentActivity';
import { ChatMessage } from './ChatMessage';
import { EarlierMessages, readEarlierNear } from './EarlierMessages';
import { Icon } from './Icon';
import { AssistantBubble, UserBubble } from './MessageBubble';
import { OutboxRows, useUnsentCount } from './Outbox';
import { BackToReply } from './ReplyQuote';
import { asText } from './toolText';

type Item<K extends TranscriptItem['kind']> = Extract<TranscriptItem, { kind: K }>;

function InputRow({ item }: { item: Item<'input'> }) {
  return (
    <UserBubble text={item.text} origin={item.origin} at={item.at}>
      {!item.started && (
        <div className="chat-command-meta" role="status">
          Waiting: the session takes it when it can.
        </div>
      )}
    </UserBubble>
  );
}

/**
 * What became of a steer the owner sent again: its message, by the IDs a
 * steer is sent again under, from this device's outbox, the gateway's, or
 * the transcript's row for it. A resend taken back is spent: only when
 * every ask was taken back does it say so.
 */
function useSentAgain(session: string, steer: string, asked: boolean): 'no' | 'sent' | 'taken_back' {
  return useChat((s) => {
    if (!asked) return 'no';
    const base = sendAgainId(session, steer);
    let takenBack = false;
    for (const id of sendAgainIds(session, steer)) {
      if (s.outbox.pending[id]) return 'sent';
      const m = s.outbox.messages[id];
      if (m) {
        if (m.state !== 'taken_back') return 'sent';
        takenBack = true;
      } else break;
    }
    if (takenBack) return 'taken_back';
    const rows = selectChat(s, session)?.commandRows ?? {};
    return Object.keys(rows).some((c) => {
      const of = messageOfCommand(c);
      return of !== undefined && (of === base || of.startsWith(`${base}.`));
    })
      ? 'sent'
      : 'no';
  });
}

function SteerRow({ session, item }: { session: string; item: Item<'steer'> }) {
  const sendAgain = useChat((s) => s.sendAgain);
  // A steer discarded, or whose delivery is unknown, goes again only when
  // the owner asks; one not delivered the gateway sends as the next turn.
  const ownerDecides =
    steerNeedsOwner(item.status) && item.origin === 'owner' && item.text !== undefined;
  const again = useSentAgain(session, item.steer, ownerDecides);
  return (
    <UserBubble text={item.text} origin={item.origin} at={item.at}>
      <div
        className="chat-command-meta"
        role="status"
        data-tone={ownerDecides && again !== 'sent' ? 'warning' : undefined}
      >
        <span>
          Steer: {steerSentence(item.status, item.cause)}
          {again === 'sent' && ' Sent again as a new message.'}
          {again === 'taken_back' && ' Sent again as a new message, then taken back.'}
        </span>
        {ownerDecides && again !== 'sent' && (
          <button type="button" onClick={() => void sendAgain(session, item.steer)}>
            Send again
          </button>
        )}
      </div>
    </UserBubble>
  );
}

function StatusLine({ text, error }: { text: string; error?: boolean }) {
  return (
    <div className={`chat-status-message${error ? ' chat-status-message--error' : ''}`} role="note">
      <Icon name={error ? 'error' : 'clock'} size={16} />
      <span>{text}</span>
    </div>
  );
}

function ContentRow({ item }: { item: Item<'content'> }) {
  switch (item.contentKind) {
    case 'assistant':
      return (
        <AssistantBubble
          text={item.body === undefined ? undefined : asText(item.body)}
          at={item.at}
        />
      );
    case 'compaction':
      return (
        <div className="chat-compaction">
          <div className="chat-compaction-marker" role="note">
            <Icon name="compact" size={16} />
            <span>Context compacted</span>
          </div>
        </div>
      );
    // Only one that names no operation gets here: the rest are their operation's.
    case 'tool_use':
      return <StatusLine text={`Tool call: ${asText(item.body ?? '')}`} />;
    case 'tool_result':
      return <StatusLine text={`Tool result: ${asText(item.body ?? '')}`} />;
    default:
      return (
        <StatusLine
          text={`Output of a kind this version of Mitzo does not show (${item.contentKind}).`}
        />
      );
  }
}

const TranscriptRow = memo(function TranscriptRow({
  session,
  item,
  canReply,
}: {
  session: string;
  item: Exclude<TranscriptItem, { kind: 'op' }>;
  canReply: boolean;
}) {
  switch (item.kind) {
    case 'input':
    case 'steer':
    case 'content':
      return (
        <ChatMessage session={session} item={item} canReply={canReply}>
          {item.kind === 'input' ? (
            <InputRow item={item} />
          ) : item.kind === 'steer' ? (
            <SteerRow session={session} item={item} />
          ) : (
            <ContentRow item={item} />
          )}
        </ChatMessage>
      );
    case 'turn_end':
      return (
        <StatusLine text={`${turnEndText(item.reason)}.`} error={item.reason !== 'cancelled'} />
      );
    case 'notice':
      return (
        <StatusLine
          text={noticeText(item.type, item.detail)}
          error={item.type === 'session.unavailable' || item.type === 'adapter.protocol_violation'}
        />
      );
    case 'unknown':
      return (
        <StatusLine text={`An event this version of Mitzo does not know (${item.type}).`} error />
      );
  }
});

/**
 * The session's rows, then the owner's messages it does not show yet, kept
 * scrolled to the end while the reader is there. Rows put in front (an
 * earlier page) keep the reader's place.
 */
export function Transcript({
  session,
  items,
  canReply = false,
}: {
  session: string;
  items: TranscriptItem[];
  /** There is a composer beside it that takes a reply. */
  canReply?: boolean;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const atEnd = useRef(true);
  /** Where it was last scrolled to, by the reader or from here. */
  const top = useRef(0);
  const shown = useRef<{ first?: string; height: number }>({ height: 0 });
  const unsent = useUnsentCount(session);
  const rows = useMemo(() => groupActivity(items), [items]);
  // The reactions are not in the events: read at each connection, so that
  // another device's are here too.
  const connects = useChat((s) => s.transcripts[session]?.connects ?? 0);
  useEffect(() => {
    if (connects > 0) void useReactions.getState().load(session);
  }, [session, connects]);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const first = items[0]?.key;
    if (atEnd.current) {
      el.scrollTop = el.scrollHeight;
      top.current = el.scrollTop;
    } else if (shown.current.first !== undefined && first !== shown.current.first) {
      // An earlier page went in front: stay on the rows being read. Its long
      // replies fold after this, so again before the page is painted.
      const keepPlace = () => {
        el.scrollTop += el.scrollHeight - shown.current.height;
        shown.current.height = el.scrollHeight;
        top.current = el.scrollTop;
      };
      keepPlace();
      requestAnimationFrame(keepPlace);
    }
    shown.current = { first, height: el.scrollHeight };
  }, [items, unsent]);
  return (
    <div
      ref={ref}
      className="chat-messages"
      role="log"
      aria-label="Conversation"
      onScroll={(e) => {
        const el = e.currentTarget;
        atEnd.current = el.scrollHeight - el.scrollTop - el.clientHeight < 48;
        const up = el.scrollTop < top.current;
        top.current = el.scrollTop;
        // Still at the end, it moved because a reply folded, not the reader.
        if (up && !atEnd.current) readEarlierNear(session, el.scrollTop);
      }}
    >
      <EarlierMessages session={session} />
      {items.length === 0 && unsent === 0 ? (
        <p className="chat-empty">Nothing in this chat yet.</p>
      ) : (
        rows.map((row) =>
          row.type === 'activity' ? (
            <AgentActivity key={row.key} session={session} ops={row.ops} replied={row.replied} />
          ) : (
            <TranscriptRow key={row.key} session={session} item={row.item} canReply={canReply} />
          ),
        )
      )}
      <OutboxRows session={session} />
      <BackToReply />
    </div>
  );
}
