// A room's header: its name, Stop, its members, and where its plan and its
// pull request stand. The members' chips are the only list of agents
// (decision 14). This Stop ends what members are doing, and is worded apart
// from the composer's, which only cancels their current turns (decision 11).

import { useCallback, useId, useRef, useState } from 'react';
import { Link } from 'react-router-dom';
import { useChat } from '../../data/chat/store';
import { pinLabel, pullRequestText } from '../../data/rooms/describe';
import { currentPins, presentMembers, stageOf, type Pin, type Room } from '../../data/rooms/room';
import { roomKey, useRooms } from '../../data/rooms/store';
import { ActionOutcome } from '../chat/ActionOutcome';
import { Icon } from '../chat/Icon';
import { useDismiss } from '../chat/useDismiss';
import { MemberChip } from './members';

function PinLine({ room, pin }: { room: Room; pin: Pin }) {
  const reviewers = [...pin.latest.keys()].map((r) => `@${r}`);
  return (
    <p className="room-line">
      <Icon name="pin" size={16} />
      {pinLabel(pin.entry)} · {stageOf(room, pin)}
      {reviewers.length > 0 && ` · reviewed by ${reviewers.join(', ')}`}
    </p>
  );
}

function StopPanel({ id, room, close }: { id: string; room: Room; close: () => void }) {
  const stop = useRooms((s) => s.stop);
  const run = (handles?: string[]) => {
    close();
    void stop(id, handles);
  };
  return (
    <>
      <p>
        Ends what an agent is doing and every process it started, drops what was on its way to it, and
        holds the room until you continue.
      </p>
      <button type="button" className="room-tap--danger" onClick={() => run()}>
        Stop the room
      </button>
      {presentMembers(room).map((m) => (
        <button key={m.handle} type="button" onClick={() => run([m.handle])}>
          Stop @{m.handle}
        </button>
      ))}
    </>
  );
}

export function RoomHeader({ id, room }: { id: string; room: Room }) {
  const [open, setOpen] = useState(false);
  const panelId = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const close = useCallback(() => setOpen(false), []);
  useDismiss(open, trigger, panel, close);
  const stopping = useChat((s) => s.actions[roomKey.stop(id)]?.state === 'sending');
  const members = presentMembers(room);
  const work = currentPins(room).filter((p) => p.entry.object.type !== 'pr').at(-1);
  const pullRequest = [...room.pullRequests.values()].at(-1);
  return (
    <header className="workspace-controls room-header">
      <div className="workspace-controls-heading">
        <Link className="chat-top-action header-action" aria-label="Back to chats" to="/chats">
          <Icon name="back" />
        </Link>
        <div className="workspace-controls-context">
          <h1>{room.name ?? 'Room'}</h1>
          {room.closed && <span>Closed</span>}
        </div>
        {!room.closed && members.length > 0 && (
          <button
            ref={trigger}
            type="button"
            className="header-action room-stop-button"
            aria-label="Stop members or the room"
            aria-expanded={open}
            aria-controls={panelId}
            disabled={stopping}
            onClick={() => setOpen(!open)}
          >
            <Icon name="stop" />
            Stop
          </button>
        )}
      </div>
      <nav className="room-chips" aria-label="Members">
        {members.map((m) => (
          <MemberChip key={m.handle} member={m} />
        ))}
      </nav>
      {work && <PinLine room={room} pin={work} />}
      {pullRequest && (
        <p className="room-line">
          <Icon name="pullRequest" size={16} />
          {pullRequestText(pullRequest)}
        </p>
      )}
      {open && (
        <div id={panelId} ref={panel} className="workspace-controls-settings room-stop-panel" role="region" aria-label="Stop members or the room">
          <StopPanel id={id} room={room} close={close} />
        </div>
      )}
      <ActionOutcome actionKey={roomKey.stop(id)} className="chat-status-message" />
    </header>
  );
}
