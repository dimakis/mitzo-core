// A room: one conversation of the owner and agents (docs/rooms.md section 6).
// Everything on it is drawn from the room's entries and the kernel's state of
// its members; it keeps nothing of its own but what is typed and which panel
// is open.

import { useEffect, useMemo } from 'react';
import { useParams } from 'react-router-dom';
import { MemberNeeds, usePresent } from '../components/rooms/members';
import { RoomComposer } from '../components/rooms/RoomComposer';
import { RoomHeader } from '../components/rooms/RoomHeader';
import { RoomLog } from '../components/rooms/RoomLog';
import { streamText } from '../data/chat/describe';
import type { Room as RoomState } from '../data/rooms/room';
import { useRooms, type PendingPost } from '../data/rooms/store';
import '../styles/chat-shared.css';
import '../styles/chat.css';
import '../styles/room.css';

function OpenRoom({ id, room, pending, stopped }: { id: string; room: RoomState; pending: PendingPost[]; stopped: string | null }) {
  const members = usePresent(room);
  return (
    <>
      <RoomHeader id={id} room={room} members={members} />
      {stopped && (
        <p className="chat-status-message" role="status">
          {stopped}
        </p>
      )}
      <RoomLog key={id} id={id} room={room} entries={room.entries} pending={pending} members={members}>
        {members.map((m) => (
          <MemberNeeds key={m.handle} member={m} />
        ))}
      </RoomLog>
      <RoomComposer id={id} room={room} members={members} />
    </>
  );
}

export function Room() {
  const { room: id = '' } = useParams();
  const openRoom = useRooms((s) => s.openRoom);
  useEffect(() => openRoom(id), [openRoom, id]);
  const open = useRooms((s) => s.rooms[id]);
  const posts = useRooms((s) => s.posts);
  const pending = useMemo(() => Object.values(posts).filter((p) => p.room === id), [posts, id]);
  const stopped = open && streamText(open.stream);
  return (
    <div className="chat-page workspace-chat room-page">
      {open && open.room.entries.length > 0 ? (
        <OpenRoom id={id} room={open.room} pending={pending} stopped={stopped ?? null} />
      ) : (
        <p className="chat-empty" role="status">
          {stopped || 'Loading this room…'}
        </p>
      )}
    </div>
  );
}
