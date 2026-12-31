// A room's log, one row for each entry in order: messages in the chat's own
// bubbles, and pins, verdicts, stops and status as lines between them. Below
// them, what this device has posted and the log does not have yet.

import { useLayoutEffect, useRef, type ReactNode } from 'react';
import { Link } from 'react-router-dom';
import { useChat } from '../../data/chat/store';
import {
  deliveryText,
  independenceText,
  pinLabel,
  publishersText,
  receiptText,
  statusText,
  VERDICT_LABELS,
} from '../../data/rooms/describe';
import type { Entry, EntryOf } from '../../data/rooms/entries';
import { deliveryKey, isStale, type Room } from '../../data/rooms/room';
import { messageIdFor, roomKey, useRooms, type PendingPost } from '../../data/rooms/store';
import { ActionOutcome } from '../chat/ActionOutcome';
import { AssistantBubble, UserBubble } from '../chat/MessageBubble';
import { StatusLine } from '../chat/StatusLine';
import { StopCard } from './Hold';
import { memberChat, memberColor } from './members';

type Message = EntryOf<'message'>;

/** What became of the owner's message for one member it mentions. */
function Receipt({ room, entry, to }: { room: Room; entry: Message; to: string }) {
  const sent = useChat((s) => s.outbox.messages[messageIdFor(entry.post ?? '', to)]);
  return (
    <div className="chat-command-meta" role="status">
      @{to}: {receiptText(room.deliveries.get(deliveryKey(entry.seq, to)), sent)}
    </div>
  );
}

/** The object a message is about, and the message it points at. */
function About({ room, entry }: { room: Room; entry: Message }) {
  const pin = entry.cites === undefined ? undefined : room.pins.get(entry.cites);
  const linked = entry.link === undefined ? undefined : room.bySeq.get(entry.link);
  return (
    <>
      {pin && <span className="room-cite">{pinLabel(pin.entry)}</span>}
      {linked?.kind === 'message' && (
        <button
          type="button"
          className="room-link"
          onClick={() => document.getElementById(`entry-${linked.seq}`)?.scrollIntoView({ block: 'center' })}
        >
          About {linked.author === 'owner' ? 'your message' : `@${linked.author}`}: “{linked.text}”
        </button>
      )}
    </>
  );
}

function MessageRow({ room, entry }: { room: Room; entry: Message }) {
  if (entry.author === 'owner') {
    return (
      <UserBubble text={entry.text} origin="owner" at={entry.at}>
        <About room={room} entry={entry} />
        {entry.mentions.map((to) => (
          <Receipt key={to} room={room} entry={entry} to={to} />
        ))}
      </UserBubble>
    );
  }
  const member = room.members.get(entry.author);
  const to = entry.mentions[0];
  const delivery = to === undefined ? undefined : room.deliveries.get(deliveryKey(entry.seq, to));
  return (
    <div className="room-post" style={memberColor(member)}>
      <div className="room-post-author">
        <strong>@{entry.author}</strong> {member?.model}
      </div>
      <AssistantBubble text={entry.text} at={entry.at} from={`@${entry.author}`} />
      <div className="room-handoff" data-state={delivery?.state}>
        {to !== undefined && <strong>→ @{to}</strong>}
        <About room={room} entry={entry} />
        {delivery && <span role="status">{deliveryText(room, delivery)}</span>}
      </div>
    </div>
  );
}

function PinRow({ room, entry }: { room: Room; entry: EntryOf<'pin'> }) {
  const pin = room.pins.get(entry.seq);
  const old = entry.supersedes === undefined ? undefined : room.pins.get(entry.supersedes);
  return (
    <StatusLine
      icon={entry.object.type === 'pr' ? 'pullRequest' : 'pin'}
      text={`@${entry.author} pinned ${pinLabel(entry)}${old ? `, which replaces ${pinLabel(old.entry)}` : ''}. ${pin ? publishersText(pin) : ''}`}
    />
  );
}

/** Struck through once it says nothing about the current version, or its reviewer has said something newer. */
function VerdictRow({ room, entry }: { room: Room; entry: EntryOf<'verdict'> }) {
  const pin = room.pins.get(entry.pin);
  const replaced = pin?.latest.get(entry.author)?.seq !== entry.seq;
  const stale = pin !== undefined && isStale(room, pin);
  const what = `@${entry.author}${entry.family ? ` (${entry.family})` : ''} ${VERDICT_LABELS[entry.verdict]}: ${pin ? pinLabel(pin.entry) : 'something not in the log'}`;
  return (
    <div className="room-verdict" data-verdict={entry.verdict}>
      {replaced || stale ? <s>{what}</s> : <strong>{what}</strong>}
      {stale ? <span>Out of date</span> : replaced && <span>Replaced by a later verdict</span>}
      {entry.note && <p>{entry.note}</p>}
      <span>{independenceText(entry)}</span>
    </div>
  );
}

function StatusRow({ room, entry }: { room: Room; entry: EntryOf<'status'> }) {
  // Its card says it.
  if (entry.event === 'hold' && entry.reason === 'start_implementing') return null;
  const text = statusText(entry);
  if (text === null) return null;
  const member = entry.event === 'turn_ended' ? room.members.get(entry.handle) : undefined;
  return (
    <StatusLine text={text} icon={entry.event === 'pull_request' ? 'pullRequest' : undefined}>
      {member && <Link to={memberChat(member)}>Open its chat</Link>}
    </StatusLine>
  );
}

function EntryRow({ id, room, entry }: { id: string; room: Room; entry: Entry }) {
  switch (entry.kind) {
    case 'message':
      return <MessageRow room={room} entry={entry} />;
    case 'pin':
      return <PinRow room={room} entry={entry} />;
    case 'verdict':
      return <VerdictRow room={room} entry={entry} />;
    case 'stop':
      return <StopCard id={id} room={room} stop={entry} />;
    case 'status':
      return <StatusRow room={room} entry={entry} />;
    case 'delivery':
      // On the message it delivers.
      return null;
    case 'unknown':
      return <StatusLine text={`An entry this version of Mitzo does not know (${entry.what}).`} error />;
  }
}

function PendingRow({ post }: { post: PendingPost }) {
  const key = roomKey.post(post.id);
  const refused = useChat((s) => s.actions[key]?.state === 'refused');
  const known = useChat((s) => s.actions[key] !== undefined && s.actions[key].state !== 'sending');
  const takeBack = useRooms((s) => s.takeBack);
  return (
    <UserBubble text={post.text} origin="owner" at={0}>
      {!known && (
        <div className="chat-command-meta" role="status">
          Sending
        </div>
      )}
      <ActionOutcome actionKey={key} className="chat-command-meta" />
      {refused && (
        <div className="chat-command-meta">
          <button type="button" onClick={() => takeBack(post.id)}>
            Edit it
          </button>
        </div>
      )}
    </UserBubble>
  );
}

/** The rows of the entries and posts it is given, and what else the caller puts under them. */
export function RoomLog({
  id,
  room,
  entries,
  pending,
  children,
}: {
  id: string;
  room: Room;
  entries: Entry[];
  pending: PendingPost[];
  children?: ReactNode;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const atEnd = useRef(true);
  // Kept at the end while the reader is there.
  useLayoutEffect(() => {
    const el = ref.current;
    if (el && atEnd.current) el.scrollTop = el.scrollHeight;
  }, [room, pending]);
  return (
    <div
      ref={ref}
      className="chat-messages"
      role="log"
      aria-label="Room"
      onScroll={({ currentTarget: el }) => {
        atEnd.current = el.scrollHeight - el.scrollTop - el.clientHeight < 48;
      }}
    >
      {entries.map((e) => (
        <div key={e.cursor} id={`entry-${e.seq}`} className="room-entry">
          <EntryRow id={id} room={room} entry={e} />
        </div>
      ))}
      {pending.map((p) => (
        <PendingRow key={p.id} post={p} />
      ))}
      {children}
    </div>
  );
}
