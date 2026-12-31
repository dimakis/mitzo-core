// A held room: why, and the owner's answers to it (docs/rooms.md section 4.5).
// Drop sits with the others and asks first, because it discards every message
// that waits (decision 12). A stop before an implementer is a card in the log,
// with what the owner needs to decide.

import { useState } from 'react';
import type { Mode } from '../../data/chat/model';
import { useChat } from '../../data/chat/store';
import {
  dropText,
  holdText,
  independenceText,
  pinLabel,
  publishersText,
  TAP_LABELS,
  VERDICT_LABELS,
} from '../../data/rooms/describe';
import type { EntryOf, Tap } from '../../data/rooms/entries';
import { isApproved, isStale, tapsFor, type Room } from '../../data/rooms/room';
import { roomKey, useRooms } from '../../data/rooms/store';
import { ActionOutcome } from '../chat/ActionOutcome';
import { MODE_NAMES } from '../chat/ModeControl';

export function HoldTaps({ id, room }: { id: string; room: Room }) {
  const [dropping, setDropping] = useState(false);
  const tap = useRooms((s) => s.tap);
  const sending = useChat((s) => s.actions[roomKey.tap(id)]?.state === 'sending');
  if (!room.hold) return null;
  const answer = (t: Tap) => {
    setDropping(false);
    void tap(id, t);
  };
  return (
    <div className="room-taps">
      {dropping ? (
        <>
          <span>{dropText(room)}</span>
          <button type="button" className="room-tap--danger" onClick={() => answer('drop')}>
            Drop them
          </button>
          <button type="button" onClick={() => setDropping(false)}>
            Keep them
          </button>
        </>
      ) : (
        tapsFor(room.hold).map((t) => (
          <button
            key={t}
            type="button"
            className={t === 'go' || t === 'continue' ? 'room-tap--primary' : undefined}
            disabled={sending}
            onClick={() => (t === 'drop' ? setDropping(true) : answer(t))}
          >
            {TAP_LABELS[t]}
          </button>
        ))
      )}
      <ActionOutcome actionKey={roomKey.tap(id)} className="chat-status-message" />
    </div>
  );
}

/** Over the composer while the room is held; for a stop, the way to its card. */
export function HoldLine({ id, room }: { id: string; room: Room }) {
  if (!room.hold) return null;
  const stop = room.hold.reason === 'start_implementing' ? room.openStop : undefined;
  return (
    <section className="room-hold" aria-label="The room is held">
      <span>{stop ? `Waiting for you: start @${stop.member}?` : holdText(room, room.hold)}</span>
      {stop ? (
        <button
          type="button"
          onClick={() => document.getElementById(`entry-${stop.seq}`)?.scrollIntoView({ block: 'center' })}
        >
          Show
        </button>
      ) : (
        <HoldTaps id={id} room={room} />
      )}
    </section>
  );
}

/** Whether a member may open a pull request without asking (decision 17). Merging is the owner's in every mode. */
const PULL_REQUESTS: Record<Mode, string> = {
  ask: 'It asks you before it opens a pull request. Only you merge.',
  agent: 'It asks you before it opens a pull request. Only you merge.',
  auto: 'In Auto it opens pull requests without asking you. Only you merge.',
};

export function StopCard({ id, room, stop }: { id: string; room: Room; stop: EntryOf<'stop'> }) {
  const member = room.members.get(stop.member);
  const mode = useChat((s) => (member ? s.sessions[member.session]?.view.mode : undefined));
  const pin = room.pins.get(stop.pin);
  const answer = room.answers.get(stop.seq);
  const open = room.openStop?.seq === stop.seq && room.hold?.reason === 'start_implementing';
  const verdicts = pin ? [...pin.latest.values()] : [];
  return (
    <section className="room-stop" aria-label={`Start @${stop.member}?`} data-open={open}>
      <h2>
        Start @{stop.member}
        {pin && ` on ${pinLabel(pin.entry)}`}?
      </h2>
      <dl>
        <dt>Review</dt>
        <dd>
          {pin && isStale(room, pin)
            ? 'Out of date: there is a newer version'
            : pin && isApproved(pin)
              ? 'Approved'
              : 'Not approved'}
          {verdicts.map((v) => (
            <span key={v.seq}>
              @{v.author} {v.family && `(${v.family}) `}
              {VERDICT_LABELS[v.verdict]}. {independenceText(v)}.
            </span>
          ))}
        </dd>
        <dt>Source</dt>
        <dd>{pin ? publishersText(pin) : 'What it cites is not in the log'}</dd>
        <dt>@{stop.member}</dt>
        <dd>
          {mode ? `${MODE_NAMES[mode]} mode` : 'Mode not read yet'} ·{' '}
          {member?.started ? 'started' : 'not started'}
          {mode && <span>{PULL_REQUESTS[mode]}</span>}
        </dd>
      </dl>
      {open ? (
        <>
          <p>
            Go starts @{stop.member} and a new window of agent turns. Not yet drops this one message.
          </p>
          <HoldTaps id={id} room={room} />
        </>
      ) : (
        <p>{answer ? `You answered: ${TAP_LABELS[answer]}` : 'Waiting: the room is held for another reason.'}</p>
      )}
    </section>
  );
}
