// An open chat's composer, as today's ChatInput core: the status rail, the text
// field, and Send, or Steer and Stop while a turn runs. It selects only the few
// values it shows, so events in the transcript do not re-render it (FE-03).
// A message written goes to the device's outbox and is shown below the
// transcript with what became of it; the gateway decides whether it goes as
// a turn or a steer (docs/app.md section 4.5). The text is the store's, so a
// message taken back returns here. ChatComposer.tsx puts it in the frame.

import type { ComponentProps } from 'react';
import { chatStateText, streamText } from '../../data/chat/describe';
import { wouldSteer } from '../../data/chat/model';
import { withQuote } from '../../data/chat/quote';
import { actionKey, selectChat, useChat } from '../../data/chat/store';
import { MISSING_CAPABILITY } from '../../data/open/picker';
import { lacks, ownerOf, useOpen } from '../../data/open/store';
import { useSession } from '../../data/store';
import { Icon } from './Icon';
import { ActionOutcome } from './ActionOutcome';
import type { ComposerFrame } from './ComposerFrame';

export type ComposerProps = ComponentProps<typeof ComposerFrame>;

export function useComposer(session: string): ComposerProps {
  const text = useChat((s) => s.drafts[session] ?? '');
  const setDraft = useChat((s) => s.setDraft);
  const setText = (t: string) => setDraft(session, t);
  const reply = useChat((s) => s.replies[session]);
  const setReply = useChat((s) => s.setReply);
  const summary = useChat((s) => {
    const c = selectChat(s, session);
    if (!c) return 'Starting the chat…';
    const state = chatStateText(c);
    // The rail says whether a message can go (today's ComposerStatus).
    return state === 'Idle' ? 'Ready' : state;
  });
  const turnState = useChat((s) => selectChat(s, session)?.view.turn?.state);
  // What this chat's harness cannot do (its manifest's capabilities):
  // the control is not offered, and says why (docs/app.md section 4.9).
  const owner = useSession((s) => ownerOf(s.kernel));
  const noSteering = useOpen((s) => lacks(s, owner, session, 'steering'));
  const stopLeavesUnknown = useOpen((s) => lacks(s, owner, session, 'interrupt_stops_tools'));
  const steers = useChat((s) => {
    const v = selectChat(s, session)?.view;
    return v ? wouldSteer(v) : false;
  }) && !noSteering;
  const closed = useChat((s) => {
    const st = selectChat(s, session)?.view.state;
    return st === 'closed' || st === 'abandoned';
  });
  // The open chat's own stream when there is one (its rows come from it), else the list's.
  const stream = useChat((s) => s.transcripts[session]?.stream ?? s.stream);
  const stopKey = actionKey.stop(session);
  const stopping = useChat((s) => s.actions[stopKey]?.state === 'sending');
  const send = useChat((s) => s.send);
  const stop = useChat((s) => s.stop);

  const running = turnState === 'running' || turnState === 'waiting' || turnState === 'cancelling';
  const streamLine = streamText(stream);
  const canSend = text.trim().length > 0 && !closed;

  const submit = () => {
    if (!canSend) return;
    // In the outbox now, shown below the transcript until it is sent; it is
    // posted again when the connection returns.
    setText('');
    setReply(session, null);
    void send(session, reply ? withQuote(reply, text) : text);
  };

  return {
    summary: streamLine ?? summary,
    warning: streamLine !== null || summary.startsWith('Waiting for you'),
    running,
    notes: (
      <>
        <ActionOutcome actionKey={stopKey} className="composer-status" />
        {running && noSteering && (
          <p className="composer-status" id={`${session}-no-steer`} role="note">
            {MISSING_CAPABILITY.steering}
          </p>
        )}
        {running && stopLeavesUnknown && (
          <p className="composer-status" id={`${session}-stop-unknown`} role="note">
            {MISSING_CAPABILITY.interrupt_stops_tools}
          </p>
        )}
      </>
    ),
    label: 'Message Mitzo',
    placeholder: closed
      ? 'This chat is closed'
      : steers
        ? 'Steer the running turn…'
        : 'Message Mitzo...',
    reply,
    onCancelReply: () => setReply(session, null),
    text,
    onText: setText,
    onSubmit: submit,
    disabled: closed,
    children: (
      <>
        {running && steers && text.trim() && (
          <button
            type="button"
            className="chat-input-btn chat-input-btn--interrupt"
            aria-label="Steer current turn"
            disabled={!canSend}
            onClick={submit}
          >
            <Icon name="interrupt" />
          </button>
        )}
        {running && noSteering && (
          <button
            type="button"
            className="chat-input-btn chat-input-btn--interrupt"
            aria-label="Steer current turn"
            aria-describedby={`${session}-no-steer`}
            title={MISSING_CAPABILITY.steering}
            disabled
          >
            <Icon name="interrupt" />
          </button>
        )}
        {running && (
          <button
            type="button"
            className="chat-input-btn chat-input-btn--stop"
            aria-label="Stop generation"
            aria-describedby={stopLeavesUnknown ? `${session}-stop-unknown` : undefined}
            title={stopLeavesUnknown ? MISSING_CAPABILITY.interrupt_stops_tools : 'Stop generation'}
            disabled={stopping || turnState === 'cancelling'}
            onClick={() => void stop(session)}
          >
            <Icon name="stop" />
          </button>
        )}
        {/* While a turn runs and cannot be steered, a message goes as the next turn. */}
        {(!running || (!steers && text.trim())) && (
          <button
            type="button"
            className="chat-input-btn chat-input-btn--send"
            aria-label="Send message"
            disabled={!canSend}
            onClick={submit}
          >
            <Icon name="sendPrompt" />
          </button>
        )}
      </>
    ),
  };
}
