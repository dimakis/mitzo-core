// A room's composer: the chat's, with recipients. Who a message goes to is
// picked, never read from its text, so the line over the field always says
// who will get a turn (docs/rooms.md section 3.2). Its Stop is "Stop
// talking": it cancels the members' current turns and nothing else
// (decision 11).

import { useState, type MouseEvent, type ReactNode } from 'react';
import { useChat } from '../../data/chat/store';
import { budgetLine } from '../../data/rooms/describe';
import { presentMembers, type Room } from '../../data/rooms/room';
import { EMPTY_DRAFT, roomKey, useRooms, type Draft } from '../../data/rooms/store';
import { ActionOutcome } from '../chat/ActionOutcome';
import { ComposerFrame } from '../chat/ComposerFrame';
import { Icon } from '../chat/Icon';

/** A mention being typed at the end of the text: it opens the picker, and is replaced by the pick. */
const TYPING = /(^|\s)@([\w-]*)$/;

/**
 * Keeps the focus where it is when a button is pressed. On a phone, taking it
 * from the field closes the keyboard and brings the tab bar back (nav.css),
 * which moves the button from under the finger before the tap is done.
 */
const keepFocus = (e: MouseEvent) => e.preventDefault();

/**
 * A message with picked recipients. Whose draft it is, who can be picked and
 * where it goes are the caller's, so it serves any list of messages.
 */
export function MessageComposer({
  draftKey,
  handles,
  closed,
  summary,
  running,
  notes,
  onSend,
  children,
}: {
  draftKey: string;
  handles: string[];
  closed: boolean;
  summary: string;
  running: boolean;
  notes?: ReactNode;
  onSend: (draft: Draft) => void;
  children?: ReactNode;
}) {
  const draft = useRooms((s) => s.drafts[draftKey] ?? EMPTY_DRAFT);
  const setDraft = useRooms((s) => s.setDraft);
  const [picking, setPicking] = useState(false);

  const typed = TYPING.exec(draft.text)?.[2];
  const offered = handles.filter((h) => h.startsWith(typed ?? ''));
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

  return (
    <ComposerFrame
      summary={summary}
      warning={false}
      running={running}
      notes={
        <>
          {notes}
          {/* Above the picker: when it wraps, the names under a finger stay where they are. */}
          <p className="room-recipients" role="status">
            {to.length > 0 ? `To ${to.map((h) => `@${h}`).join(', ')}` : 'To no one: it is posted, and starts no agent'}
          </p>
          {(picking || typed !== undefined) && (
            <div className="room-picker" role="group" aria-label="Who gets this message" onMouseDown={keepFocus}>
              {offered.map((h) => (
                <button key={h} type="button" aria-pressed={to.includes(h)} onClick={() => toggle(h)}>
                  @{h}
                </button>
              ))}
              {!typed && handles.length > 1 && (
                <button type="button" onClick={() => pick(handles)}>
                  Everyone
                </button>
              )}
              {offered.length === 0 && <span>No member has that name</span>}
            </div>
          )}
        </>
      }
      label="Message the room"
      placeholder={closed ? 'This room is closed' : 'Message…'}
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
          onMouseDown={keepFocus}
          disabled={closed}
          onClick={() => setPicking(!picking)}
        >
          <Icon name="mention" />
        </button>
      }
    >
      {children}
      <button
        type="button"
        className="chat-input-btn chat-input-btn--send"
        aria-label="Send message"
        disabled={!canSend}
        onMouseDown={keepFocus}
        onClick={submit}
      >
        <Icon name="sendPrompt" />
      </button>
    </ComposerFrame>
  );
}

export function RoomComposer({ id, room }: { id: string; room: Room }) {
  const post = useRooms((s) => s.post);
  const stopTalking = useRooms((s) => s.stopTalking);
  const members = presentMembers(room);
  const working = useChat(
    (s) =>
      members.filter((m) => {
        const turn = s.sessions[m.session]?.view.turn;
        return turn !== undefined && turn.state !== 'ended';
      }).length,
  );
  return (
    <MessageComposer
      draftKey={id}
      handles={members.map((m) => m.handle)}
      closed={room.closed}
      summary={[budgetLine(room), working > 0 && `${working} working`].filter(Boolean).join(' · ')}
      running={working > 0}
      notes={members.map((m) => (
        <ActionOutcome key={m.handle} actionKey={roomKey.cancel(m.session)} className="composer-status" />
      ))}
      onSend={(draft) => void post(id, draft)}
    >
      {working > 0 && (
        <button
          type="button"
          className="room-stop-talking"
          title="Cancels the agents’ current turns, and nothing else"
          onMouseDown={keepFocus}
          onClick={() => void stopTalking(id)}
        >
          <Icon name="stop" size={16} />
          Stop talking
        </button>
      )}
    </MessageComposer>
  );
}
