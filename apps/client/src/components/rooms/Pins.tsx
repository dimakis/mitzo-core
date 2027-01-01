// What the members have pinned, and what was said of it: one line under the
// members, and the sheet it opens with every version and verdict.

import { useState } from 'react';
import { objectText, pinLabel, publishersText, shortHash } from '../../data/rooms/describe';
import type { Verdict } from '../../data/rooms/entries';
import { currentPins, isStale, stageOf, type Pin, type Room } from '../../data/rooms/room';
import { Icon } from '../chat/Icon';
import { Sheet } from '../Sheet';

export function VerdictPill({ verdict }: { verdict: Verdict }) {
  return (
    <span className="room-verdict" data-verdict={verdict}>
      {verdict}
    </span>
  );
}

/** Why what was said of a version no longer holds, or null while it does. */
export function staleText(room: Room, pin: Pin): string | null {
  if (!isStale(room, pin)) return null;
  const by = pin.supersededBy === undefined ? undefined : room.pins.get(pin.supersededBy);
  if (!by) return 'stale · its head has moved';
  // Every pin of a pull request has the same label; its head tells them apart.
  const { object } = by.entry;
  return object.type === 'pr'
    ? `stale · pinned again at head ${shortHash(object.head)}`
    : `stale · ${pinLabel(by.entry)} supersedes`;
}

function Version({ room, pin }: { room: Room; pin: Pin }) {
  const stale = staleText(room, pin);
  return (
    <div className="room-version" data-stale={stale !== null}>
      <strong>
        {pinLabel(pin.entry)}
        {stale ? <span className="room-tag room-tag--warning">{stale}</span> : ' · current'}
      </strong>
      <span className="room-ref">{objectText(pin.entry.object)}</span>
      <span>{publishersText(pin)}</span>
      {[...pin.latest.values()].map((v) => (
        <span key={v.seq}>
          @{v.author} {v.family && `(${v.family}) `}
          <VerdictPill verdict={v.verdict} />
        </span>
      ))}
      {pin.latest.size === 0 && <span className="room-ref">No verdict yet</span>}
    </div>
  );
}

const lineName = (pin: Pin) =>
  pin.entry.object.type === 'pr' ? 'Pull request' : pin.entry.object.type === 'commit' ? 'Code' : pin.entry.title;

function PinsSheet({ room, onClose }: { room: Room; onClose: () => void }) {
  return (
    <Sheet
      title="Pins and verdicts"
      summary="Exact references. A new version supersedes the last; its verdicts go stale and say nothing about the new one."
      onClose={onClose}
    >
      {currentPins(room).map((current) => {
        const stage = stageOf(room, current);
        return (
          <section key={current.line} className="room-pin-line">
            <div>
              <h3>{lineName(current)}</h3>
              <span className="room-tag" data-stage={stage}>
                {stage}
              </span>
            </div>
            {[...room.pins.values()]
              .filter((p) => p.line === current.line)
              .reverse()
              .map((p) => (
                <Version key={p.entry.seq} room={room} pin={p} />
              ))}
          </section>
        );
      })}
    </Sheet>
  );
}

export function PinsLine({ room }: { room: Room }) {
  const [open, setOpen] = useState(false);
  const pins = currentPins(room);
  if (pins.length === 0) return null;
  // The pull request has a line of its own, with its state (decision 16).
  const work = pins.filter((p) => p.entry.object.type !== 'pr');
  return (
    <>
      <button type="button" className="room-line" onClick={() => setOpen(true)}>
        <Icon name="pin" size={16} />
        <span>
          {['Pins', ...work.map((p) => `${pinLabel(p.entry)} ${stageOf(room, p)}`)].join(' · ')}
        </span>
        <Icon name="right" size={16} />
      </button>
      {open && <PinsSheet room={room} onClose={() => setOpen(false)} />}
    </>
  );
}
