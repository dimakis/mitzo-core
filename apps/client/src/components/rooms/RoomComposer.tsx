// A room's composer: the chat's, with recipients. Who a message goes to is
// picked, never read from its text, so the line over the field always says
// who will get it (docs/rooms.md section 3.2). Its Stop is "Stop
// talking": it cancels the members' current turns and nothing else
// (decision 11).

import { useState, type ReactNode } from 'react';
import { useChat } from '../../data/chat/store';
import { roomLine } from '../../data/rooms/describe';
import type { Room } from '../../data/rooms/room';
import { EMPTY_DRAFT, roomKey, useRooms, type Draft } from '../../data/rooms/store';
import { ActionOutcome } from '../chat/ActionOutcome';
import { ComposerFrame } from '../chat/ComposerFrame';
import { Icon } from '../chat/Icon';
import { HoldActions } from './Hold';
import { memberColor, type Present } from './members';

/** A mention being typed at the end of the text: it opens the picker, and is replaced by the pick. */
const TYPING = /(^|\s)@([\w-]*)$/;

/**
 * A message with picked recipients. Whose draft it is, who can be picked and
 * where it goes are the caller's, so it serves any list of messages.
 */
export function MessageComposer({
  draftKey,
  members,
  closed,
  summary,
  warning = false,
  actions,
  notes,
  onSend,
  children,
}: {
  draftKey: string;
  members: Present[];
  closed: boolean;
  summary: string;
  warning?: boolean;
  /** Buttons at the end of the status line. */
  actions?: ReactNode;
  notes?: ReactNode;
  onSend: (draft: Draft) => void;
  children?: ReactNode;
}) {
  const draft = useRooms((s) => s.drafts[draftKey] ?? EMPTY_DRAFT);
  const setDraft = useRooms((s) => s.setDraft);
  const [picking, setPicking] = useState(false);

  const typed = TYPING.exec(draft.text)?.[2];
  const handles = members.map((m) => m.handle);
  const offered = members.filter((m) => m.handle.startsWith(typed ?? ''));
  const working = members.filter((m) => m.status.state === 'working');
  const to = draft.mentions.filter((h) => handles.includes(h));
  const pick = (mentions: string[]) => {
    setDraft(draftKey, { mentions, text: draft.text.replace(TYPING, '$1') });
    if (typed !== undefined) setPicking(false);
  };
  const toggle = (h: string) => pick(to.includes(h) ? to.filter((x) => x !== h) : [...to, h]);

  const canSend = draft.text.trim().length > 0 && !closed;
  const submit = () => {
    if (!canSend) return;
    setPicking(false);
    setDraft(draftKey, { ...EMPTY_DRAFT, link: undefined });
    onSend({ ...draft, mentions: to });
  };

  const others = to.length > 0 && working.some((m) => !to.includes(m.handle));
  const goesTo =
    to.length > 0 ? `To ${to.map((h) => `@${h}`).join(', ')}${others ? ' · others continue' : ''}` : 'No mention';
  return (
    <ComposerFrame
      summary={summary}
      warning={warning}
      running={working.length > 0 && !warning}
      aside={
        <>
          {(to.length > 0 || !warning || !actions) && (
            <span className="room-recipients" role="status" title={goesTo}>
              {goesTo}
            </span>
          )}
          {actions}
        </>
      }
      notes={notes}
      label="Message the room"
      placeholder={closed ? 'This room is closed' : 'Message… @ to choose agents'}
      text={draft.text}
      onText={(text) => setDraft(draftKey, { text })}
      onSubmit={submit}
      disabled={closed}
      tools={
        <button
          type="button"
          className="chat-input-btn"
          aria-label="Choose who gets this message"
          aria-expanded={picking}
          disabled={closed}
          onClick={() => setPicking(!picking)}
        >
          <span className="room-at" aria-hidden="true">
            @
          </span>
          <span className="room-at-dots" aria-hidden="true">
            {members
              .filter((m) => to.includes(m.handle))
              .slice(0, 4)
              .map((m) => (
                <i key={m.handle} style={memberColor(m)} />
              ))}
          </span>
        </button>
      }
      picker={
        (picking || typed !== undefined) && (
          <div className="room-picker" role="group" aria-label="Who gets this message">
            {!typed && members.length > 1 && (
              <button
                type="button"
                aria-pressed={to.length === handles.length}
                onClick={() => pick(to.length === handles.length ? [] : handles)}
              >
                All
              </button>
            )}
            {offered.map((m) => (
              <button
                key={m.handle}
                type="button"
                aria-label={`@${m.handle}`}
                aria-pressed={to.includes(m.handle)}
                style={memberColor(m)}
                onClick={() => toggle(m.handle)}
              >
                <i className="room-dot" aria-hidden="true" />@{m.handle}
                <small>{m.status.label}</small>
              </button>
            ))}
            {offered.length === 0 && <span>No member has that name</span>}
          </div>
        )
      }
    >
      {children}
      <button
        type="button"
        className="chat-input-btn chat-input-btn--send"
        aria-label="Send message"
        title={to.length > 0 ? `Send ${goesTo.toLowerCase()}` : 'Send · no mention'}
        disabled={!canSend}
        onClick={submit}
      >
        <Icon name="sendPrompt" />
      </button>
    </ComposerFrame>
  );
}

export function RoomComposer({ id, room, members }: { id: string; room: Room; members: Present[] }) {
  const post = useRooms((s) => s.post);
  const stopTalking = useRooms((s) => s.stopTalking);
  // A turn that waits for an approval is one to cancel too.
  const inTurn = useChat((s) =>
    members.some((m) => {
      const turn = s.sessions[m.session]?.view.turn;
      return turn !== undefined && turn.state !== 'ended';
    }),
  );
  const line = roomLine(room, members);
  return (
    <MessageComposer
      draftKey={id}
      members={members}
      closed={room.closed}
      summary={line.text}
      warning={line.warning}
      actions={room.hold && <HoldActions id={id} room={room} />}
      notes={members.map((m) => (
        <ActionOutcome key={m.handle} actionKey={roomKey.cancel(m.session)} className="composer-status" />
      ))}
      onSend={(draft) => void post(id, draft)}
    >
      {inTurn && (
        <button
          type="button"
          className="room-stop-talking"
          title="Cancels the agents’ current turns, and nothing else"
          onClick={() => void stopTalking(id)}
        >
          <Icon name="stop" size={16} />
          Stop talking
        </button>
      )}
    </MessageComposer>
  );
}
