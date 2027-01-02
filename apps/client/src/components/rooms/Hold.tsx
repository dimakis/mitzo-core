// A held room: the owner's answers to it (docs/rooms.md section 4.5), at the
// end of the composer's status line. Drop sits with the others and asks first,
// because it discards every message that waits (decision 12). A stop before an
// implementer is a card in the log, with what the owner needs to decide.

import { useState } from 'react';
import type { Mode } from '../../data/chat/model';
import { useChat } from '../../data/chat/store';
import { dropText, independenceText, pinLabel, publisherNames, TAP_LABELS, VERDICT_LABELS } from '../../data/rooms/describe';
import type { EntryOf, Tap } from '../../data/rooms/entries';
import { tapsFor, type Room } from '../../data/rooms/room';
import { roomKey, useRooms } from '../../data/rooms/store';
import { ActionOutcome } from '../chat/ActionOutcome';
import { Icon } from '../chat/Icon';
import { MODE_NAMES } from '../chat/ModeControl';
import { staleText } from './Pins';

function HoldTaps({ id, room }: { id: string; room: Room }) {
  const [dropping, setDropping] = useState(false);
  const tap = useRooms((s) => s.tap);
  const sending = useChat((s) => s.actions[roomKey.tap(id)]?.state === 'sending');
  if (!room.hold) return null;
  const answer = (t: Tap) => {
    setDropping(false);
    void tap(id, t);
  };
  return (
    <div className="room-taps" role="group" aria-label="The room is held" data-asking={dropping}>
      {dropping ? (
        <>
          <span>{dropText(room)}</span>
          <button type="button" data-tone="danger" onClick={() => answer('drop')}>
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
            data-tone={t === 'go' || t === 'continue' ? 'primary' : undefined}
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

/** On the composer's status line while the room is held; for a stop, the way to its card. */
export function HoldActions({ id, room }: { id: string; room: Room }) {
  if (!room.hold) return null;
  const stop = room.hold.reason === 'start_implementing' ? room.openStop : undefined;
  if (!stop) return <HoldTaps id={id} room={room} />;
  return (
    <div className="room-taps">
      <button
        type="button"
        onClick={() => document.getElementById(`entry-${stop.seq}`)?.scrollIntoView({ block: 'center' })}
      >
        Show
      </button>
    </div>
  );
}

/** Whether a member may open a pull request without asking (decision 17). Merging is the owner's in every mode. */
const PULL_REQUESTS: Record<Mode, string> = {
  ask: 'It asks you before it opens a pull request. Only you merge.',
  agent: 'It asks you before it opens a pull request. Only you merge.',
  auto: 'In Auto it opens pull requests without asking you. Only you merge.',
};

const ANSWERS: Record<Tap, (member: string) => string> = {
  go: (member) => `Go · you started @${member}`,
  not_yet: () => 'Not yet · this message was dropped',
  drop: () => 'Drop · what waited was dropped',
  continue: () => 'You continued the room',
};

export function StopCard({ id, room, stop }: { id: string; room: Room; stop: EntryOf<'stop'> }) {
  const member = room.members.get(stop.member);
  const mode = useChat((s) => (member ? s.sessions[member.session]?.view.mode : undefined));
  const pin = room.pins.get(stop.pin);
  const answer = room.answers.get(stop.seq);
  const open = room.openStop?.seq === stop.seq && room.hold?.reason === 'start_implementing';
  const verdicts = pin ? [...pin.latest.values()] : [];
  return (
    <section className="room-card" aria-label={`Start @${stop.member}?`} data-open={open}>
      <p className="room-kicker">
        <Icon name="pause" size={16} />
        Room stop · start implementing
      </p>
      <h2>
        Start @{stop.member}
        {pin && ` on ${pinLabel(pin.entry)}`}?
      </h2>
      <dl>
        <dt>Cited</dt>
        <dd>{pin ? `${pinLabel(pin.entry)} · ${staleText(room, pin) ?? 'current, not superseded'}` : 'What it cites is not in the log'}</dd>
        <dt>Verdicts</dt>
        <dd>
          {verdicts.map((v) => (
            <span key={v.seq}>
              {VERDICT_LABELS[v.verdict]} by @{v.author}
              {v.family && ` (${v.family})`} · independent: {independenceText(v)}
            </span>
          ))}
          {verdicts.length === 0 && 'none'}
        </dd>
        {pin && (
          <>
            <dt>Published by</dt>
            <dd>{publisherNames(pin)}</dd>
          </>
        )}
        <dt>@{stop.member}</dt>
        <dd>
          {mode ? MODE_NAMES[mode] : 'Mode not read yet'} ·{' '}
          {member?.started ? 'started' : 'not started'} in this room
          {mode && <span>{PULL_REQUESTS[mode]}</span>}
        </dd>
      </dl>
      {open ? (
        <>
          <HoldTaps id={id} room={room} />
          <p className="room-card-note">
            Go starts @{stop.member} and a new window of agent turns. Not yet drops this one message. Drop
            discards everything that waits.
          </p>
        </>
      ) : (
        <p className="room-card-result">
          {answer && <Icon name={answer === 'go' ? 'check' : 'close'} size={16} />}
          {answer ? ANSWERS[answer](stop.member) : 'Waiting: the room is held for another reason.'}
        </p>
      )}
    </section>
  );
}
