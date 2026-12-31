// A room's members as the screen shows them: the chip with what the kernel
// says each is doing, and what each needs from the owner, inline.

import { useEffect, useMemo } from 'react';
import { Link } from 'react-router-dom';
import { useChat } from '../../data/chat/store';
import { useNeedsYou } from '../../data/needs-you/store';
import { memberStatus, type MemberStatus } from '../../data/rooms/describe';
import { presentMembers, type Member, type Room } from '../../data/rooms/room';
import { PendingApproval } from '../chat/ApprovalCard';
import { ChatNeedsYou } from '../chat/ChatNeedsYou';
import { StopStatus } from '../chat/StopStatus';

/** The member's own colour, the same everywhere in the room. */
export const memberColor = (m: Member | undefined) =>
  ({ '--agent-color': m ? `var(--seat-color-${(m.order % 8) + 1})` : 'var(--seat-color-default)' }) as React.CSSProperties;

export const memberChat = (m: Member) => `/chats/${encodeURIComponent(m.session)}`;

export type Present = Member & { status: MemberStatus };

/** The members still in the room, each with what it is doing. */
export function usePresent(room: Room): Present[] {
  const sessions = useChat((s) => s.sessions);
  const holds = useChat((s) => s.outbox.holds);
  const items = useNeedsYou((s) => s.view?.items);
  return useMemo(
    () =>
      presentMembers(room).map((m) => ({
        ...m,
        status: memberStatus(
          m,
          sessions[m.session],
          holds[m.session],
          items?.filter((i) => i.session === m.session) ?? [],
        ),
      })),
    [room, sessions, holds, items],
  );
}

/** Opens the member's own chat, with its tool calls. */
export function MemberChip({ member }: { member: Present }) {
  const { state, label, detail } = member.status;
  return (
    <Link
      to={memberChat(member)}
      className="room-chip"
      style={memberColor(member)}
      data-state={state}
      aria-label={`@${member.handle}: ${label}`}
      title={detail}
    >
      <i aria-hidden="true" />
      <strong>@{member.handle}</strong>
      {state !== 'idle' && <span>{label}</span>}
      {member.mediation && <span>{member.mediation} checks</span>}
    </Link>
  );
}

/** Follows the member's chat only while it waits, because its approval is in that chat's own events. */
function MemberApproval({ session }: { session: string }) {
  const openChat = useChat((s) => s.openChat);
  const mode = useChat((s) => s.sessions[session]?.view.mode);
  useEffect(() => openChat(session), [openChat, session]);
  return mode ? <PendingApproval session={session} mode={mode} /> : null;
}

/** What one member needs from the owner, under its name; nothing when it needs nothing. */
export function MemberNeeds({ member }: { member: Present }) {
  const { session, handle } = member;
  const { state, detail } = member.status;
  const asks = useChat((s) => s.sessions[session]?.view.awaiting_approval ?? false);
  const listed = useNeedsYou(
    (s) => s.view?.items.some((i) => i.session === session && !i.kind.startsWith('approval_')) ?? false,
  );
  const stopped = state === 'stop_incomplete';
  const told = detail !== undefined && !listed && !asks && !stopped;
  if (!asks && !listed && !stopped && !told) return null;
  return (
    <section className="room-card" aria-label={`@${handle} needs you`} data-open style={memberColor(member)}>
      <p className="room-kicker">
        <i aria-hidden="true" />@{handle} · {asks ? 'needs approval' : 'needs you'}
      </p>
      {told && <p className="chat-status-message">{detail}</p>}
      {stopped && <StopStatus session={session} />}
      {asks && <MemberApproval session={session} />}
      <ChatNeedsYou session={session} />
    </section>
  );
}
