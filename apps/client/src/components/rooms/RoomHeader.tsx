// A room's header: its name, Stop, its members, and where its plan and its
// pull request stand. The members' chips are the only list of agents
// (decision 14). This Stop ends what members are doing, and is worded apart
// from the composer's, which only cancels their current turns (decision 11).

import { useCallback, useId, useRef, useState } from 'react';
import { Link } from 'react-router-dom';
import { useChat } from '../../data/chat/store';
import { pullRequestText } from '../../data/rooms/describe';
import { presentMembers, type Room } from '../../data/rooms/room';
import { roomKey, useRooms } from '../../data/rooms/store';
import { ActionOutcome } from '../chat/ActionOutcome';
import { Icon } from '../chat/Icon';
import { useDismiss } from '../chat/useDismiss';
import { MemberChip, type Present } from './members';
import { PinsLine } from './Pins';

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
      <button type="button" data-tone="danger" onClick={() => run()}>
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

export function RoomHeader({ id, room, members }: { id: string; room: Room; members: Present[] }) {
  const [open, setOpen] = useState(false);
  const panelId = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const close = useCallback(() => setOpen(false), []);
  useDismiss(open, trigger, panel, close);
  const stopping = useChat((s) => s.actions[roomKey.stop(id)]?.state === 'sending');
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
        <Link className="chat-top-action header-action" aria-label="New chat" to="/new">
          <Icon name="edit" />
        </Link>
      </div>
      <nav className="room-chips" aria-label="Members">
        {members.map((m) => (
          <MemberChip key={m.handle} member={m} />
        ))}
      </nav>
      <PinsLine room={room} />
      {pullRequest && (
        <p className="room-line">
          <Icon name="pullRequest" size={16} />
          <span>{pullRequestText(pullRequest)}</span>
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
