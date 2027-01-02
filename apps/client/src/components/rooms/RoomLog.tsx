// A room's log, one row for each entry in order: messages in the chat's own
// bubbles, an agent's in a card of its own colour, and pins, verdicts, stops
// and status as lines between them. Below them, what this device has posted
// and the log does not have yet.

import { Fragment, useLayoutEffect, useMemo, useRef, type ReactNode } from 'react';
import { Link } from 'react-router-dom';
import { useChat } from '../../data/chat/store';
import {
  deliveryText,
  independenceText,
  objectText,
  pinLabel,
  publisherNames,
  publishersText,
  pullRequestState,
  receiptText,
  shortHash,
  statusDetail,
  statusText,
} from '../../data/rooms/describe';
import type { Entry, EntryOf } from '../../data/rooms/entries';
import { deliveryKey, pullRequestKey, type Room } from '../../data/rooms/room';
import { messageIdFor, roomKey, useRooms, type PendingPost } from '../../data/rooms/store';
import { ActionOutcome } from '../chat/ActionOutcome';
import { Icon, type IconName } from '../chat/Icon';
import { AssistantBubble, MessageTime, UserBubble } from '../chat/MessageBubble';
import { StopCard } from './Hold';
import { memberChat, memberColor, type Present } from './members';
import { staleText, VerdictPill } from './Pins';

type Message = EntryOf<'message'>;

/** What became of the owner's message for one member it mentions. */
function Receipt({ room, entry, to }: { room: Room; entry: Message; to: string }) {
  const sent = useChat((s) => s.outbox.messages[messageIdFor(entry.post ?? '', to)]);
  const delivery = room.deliveries.get(deliveryKey(entry.seq, to));
  const settled = delivery?.state === 'outcome' && delivery.code === undefined;
  return (
    <div className="chat-command-meta" role="status" data-tone={settled ? undefined : 'warning'}>
      <span>
        <i className="room-dot" aria-hidden="true" />@{to} · {receiptText(delivery, sent)}
      </span>
    </div>
  );
}

/** The object a message is about, and the message it points at. */
function About({ room, entry }: { room: Room; entry: Message }) {
  const pin = entry.cites === undefined ? undefined : room.pins.get(entry.cites);
  const linked = entry.link === undefined ? undefined : room.bySeq.get(entry.link);
  return (
    <>
      {pin && (
        <span className="room-tag">
          <Icon name="pin" size={12} />
          {pinLabel(pin.entry)}
        </span>
      )}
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

function MessageRow({ room, entry, working }: { room: Room; entry: Message; working: boolean }) {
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
    <article className="room-post" style={memberColor(member)}>
      <div className="room-post-author">
        <i className="room-dot" aria-hidden="true" />
        <strong>@{entry.author}</strong>
        <span>{member?.model}</span>
        <MessageTime at={entry.at} brief />
      </div>
      <AssistantBubble text={entry.text} from={`@${entry.author}`}>
        <div className="room-handoff" data-state={delivery?.state}>
          {to !== undefined && (
            <strong>
              <Icon name="right" size={14} />@{to}
            </strong>
          )}
          <About room={room} entry={entry} />
          {delivery && <span role="status">{deliveryText(room, delivery)}</span>}
        </div>
        {working && (
          <div className="room-working">
            <span className="session-activity-bars" aria-hidden="true">
              <i />
              <i />
              <i />
            </span>
            Working…
          </div>
        )}
      </AssistantBubble>
    </article>
  );
}

/** Something that happened between messages: a line, and what there is to say of it. */
function EventRow({
  icon = 'info',
  title,
  tags,
  at,
  stale,
  error,
  children,
}: {
  icon?: IconName;
  title: string;
  tags?: ReactNode;
  at: number;
  stale?: boolean;
  error?: boolean;
  children?: ReactNode;
}) {
  return (
    <div className="room-event" role="note" data-stale={stale} data-error={error}>
      <div className="room-event-title">
        <Icon name={icon} size={16} />
        <strong>{title}</strong>
        {tags}
        <MessageTime at={at} brief />
      </div>
      {children}
    </div>
  );
}

/** A pull request at the head that was pinned, and its state as the room's log last recorded it. */
function PullRequestCard({ room, entry }: { room: Room; entry: EntryOf<'pin'> }) {
  if (entry.object.type !== 'pr') return null;
  const pin = room.pins.get(entry.seq);
  const stale = pin ? staleText(room, pin) : null;
  const live = room.pullRequests.get(pullRequestKey(entry.object));
  const { repository, number, head } = entry.object;
  const merged = live?.state === 'merged';
  // The recorded state is of the head it was recorded for.
  const moved = live && live.head !== head ? `Now at head ${shortHash(live.head)} · ` : '';
  return (
    <section className="room-card" aria-label={`Pull request ${number}`}>
      <p className="room-kicker">
        <Icon name="pullRequest" size={16} />
        {repository} #{number} · head {shortHash(head)}
        {stale && <span className="room-tag room-tag--warning">{stale}</span>}
      </p>
      <h2>{entry.title}</h2>
      <p className="room-card-result">
        {merged ? <Icon name="check" size={16} /> : <i className="room-dot" aria-hidden="true" />}
        {live ? moved + pullRequestState(live) : 'Its state is not in the log yet'}
      </p>
      {!merged && live?.state !== 'closed' && (
        <p className="room-card-note">Merging is your own act; no agent can merge.</p>
      )}
    </section>
  );
}

function PinRow({ room, entry }: { room: Room; entry: EntryOf<'pin'> }) {
  const pin = room.pins.get(entry.seq);
  const old = entry.supersedes === undefined ? undefined : room.pins.get(entry.supersedes);
  return (
    <>
      <EventRow
        icon="pin"
        title={`@${entry.author} pinned ${pinLabel(entry)}`}
        tags={old && <span className="room-tag">supersedes {pinLabel(old.entry)}</span>}
        at={entry.at}
      >
        <p>
          <span className="room-ref">{objectText(entry.object)}</span>
          {pin && ` · ${publishersText(pin)}`}
        </p>
      </EventRow>
      <PullRequestCard room={room} entry={entry} />
    </>
  );
}

/** Struck through once it says nothing about the current version, or its reviewer has said something newer. */
function VerdictRow({ room, entry }: { room: Room; entry: EntryOf<'verdict'> }) {
  const pin = room.pins.get(entry.pin);
  // Nothing is known of a pin the log does not have; the title says it is missing.
  const stale = pin
    ? (staleText(room, pin) ??
      (pin.latest.get(entry.author)?.seq === entry.seq ? null : 'replaced by a later verdict'))
    : null;
  const model = room.members.get(entry.author)?.model;
  return (
    <EventRow
      icon="review"
      title={`@${entry.author} on ${pin ? pinLabel(pin.entry) : 'something not in the log'}`}
      tags={
        <>
          <VerdictPill verdict={entry.verdict} />
          {stale && <span className="room-tag room-tag--warning">{stale}</span>}
        </>
      }
      at={entry.at}
      stale={stale !== null}
    >
      {entry.note && <p>{entry.note}</p>}
      <p>
        {[entry.family, model, pin && `publisher ${publisherNames(pin)}`, `independent: ${independenceText(entry)}`]
          .filter(Boolean)
          .join(' · ')}
      </p>
    </EventRow>
  );
}

function StatusRow({ room, entry }: { room: Room; entry: EntryOf<'status'> }) {
  // Its card says it.
  if (entry.event === 'hold' && entry.reason === 'start_implementing') return null;
  const text = statusText(entry);
  if (text === null) return null;
  const detail = statusDetail(entry, room);
  const member = entry.event === 'turn_ended' ? room.members.get(entry.handle) : undefined;
  return (
    <EventRow title={text} icon={entry.event === 'pull_request' ? 'pullRequest' : undefined} at={entry.at}>
      {detail && <p>{detail}</p>}
      {member && <Link to={memberChat(member)}>Open its chat</Link>}
    </EventRow>
  );
}

function EntryRow({ id, room, entry, working }: { id: string; room: Room; entry: Entry; working: boolean }) {
  switch (entry.kind) {
    case 'message':
      return <MessageRow room={room} entry={entry} working={working} />;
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
      return (
        <EventRow
          icon="error"
          title={`An entry this version of Mitzo does not know (${entry.what}).`}
          at={entry.at}
          error
        />
      );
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
          {post.accepted ? 'Sent, not in the room yet' : 'Sending'}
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

const dayOf = (at: number) =>
  new Date(at).toLocaleDateString(undefined, { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' });

/** The rows of the entries and posts it is given, and what else the caller puts under them. */
export function RoomLog({
  id,
  room,
  entries,
  pending,
  members,
  children,
}: {
  id: string;
  room: Room;
  entries: Entry[];
  pending: PendingPost[];
  members: Present[];
  children?: ReactNode;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const atEnd = useRef(true);
  const top = useRef(0);
  // Kept at the end while the reader is there: when a row comes, when a card in
  // it opens later, and when the composer grows and takes some of its height.
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const stay = () => {
      if (!atEnd.current) return;
      el.scrollTop = el.scrollHeight;
      top.current = el.scrollTop;
    };
    stay();
    const rows = new MutationObserver(stay);
    rows.observe(el, { childList: true, subtree: true });
    const size = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(stay);
    size?.observe(el);
    return () => {
      rows.disconnect();
      size?.disconnect();
    };
  }, []);
  // The last thing each member at work has said, which is where its work shows.
  const at = useMemo(() => {
    const working = new Set(members.filter((m) => m.status.state === 'working').map((m) => m.handle));
    const last = new Map<string, number>();
    for (const e of entries) if (e.kind === 'message' && working.has(e.author)) last.set(e.author, e.seq);
    return new Set(last.values());
  }, [entries, members]);
  return (
    <div
      ref={ref}
      className="chat-messages"
      role="log"
      aria-label="Room"
      onScroll={({ currentTarget: el }) => {
        // Only going up leaves the end. The log can also be short of it because
        // it just lost height, and this event can come before `stay` runs.
        if (el.scrollHeight - el.scrollTop - el.clientHeight < 48) atEnd.current = true;
        else if (el.scrollTop < top.current) atEnd.current = false;
        top.current = el.scrollTop;
      }}
    >
      {entries.map((e, i) => (
        <Fragment key={e.cursor}>
          {(i === 0 || dayOf(entries[i - 1].at) !== dayOf(e.at)) && <p className="room-day">{dayOf(e.at)}</p>}
          <div id={`entry-${e.seq}`} className="room-entry">
            <EntryRow id={id} room={room} entry={e} working={at.has(e.seq)} />
          </div>
        </Fragment>
      ))}
      {pending.map((p) => (
        <PendingRow key={p.id} post={p} />
      ))}
      {children}
    </div>
  );
}
