// The composer, as today's ChatInput core: the status rail, the text field,
// and Send, or Steer and Stop while a turn runs. It selects only the few
// values it shows, so events in the transcript do not re-render it (FE-03).
// Its text is kept until the kernel admits the message.

import { memo, useState, type KeyboardEvent } from 'react';
import { chatStateText, streamText } from '../../data/chat/describe';
import { wouldSteer } from '../../data/chat/model';
import { actionKey, selectChat, useChat } from '../../data/chat/store';
import { Icon } from './Icon';
import { ActionOutcome } from './ActionOutcome';

/** Enter sends on a device with a keyboard; on a phone it is a new line. */
function enterSends(): boolean {
  return typeof window.matchMedia === 'function' && window.matchMedia('(pointer: fine)').matches;
}

export const Composer = memo(function Composer({ session }: { session: string }) {
  const [text, setText] = useState('');
  const summary = useChat((s) => {
    const c = selectChat(s, session);
    return c ? chatStateText(c) : 'Unknown chat';
  });
  const turnState = useChat((s) => selectChat(s, session)?.view.turn?.state);
  const steers = useChat((s) => {
    const v = selectChat(s, session)?.view;
    return v ? wouldSteer(v) : false;
  });
  const closed = useChat((s) => {
    const st = selectChat(s, session)?.view.state;
    return st === 'closed' || st === 'abandoned';
  });
  const stream = useChat((s) => s.stream);
  const composeKey = actionKey.compose(session);
  const sending = useChat((s) => s.actions[composeKey]?.state === 'sending');
  const cancelling = useChat((s) => s.actions[actionKey.cancel(session)]?.state === 'sending');
  const send = useChat((s) => s.send);
  const cancel = useChat((s) => s.cancel);

  const running = turnState === 'running' || turnState === 'waiting' || turnState === 'cancelling';
  const streamLine = streamText(stream);
  const tone = streamLine ? 'warning' : summary.startsWith('Waiting for you') ? 'warning' : 'normal';
  const canSend = text.trim().length > 0 && !sending && !closed;

  const submit = async () => {
    if (!canSend) return;
    if (await send(session, text)) setText('');
  };

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing && enterSends()) {
      e.preventDefault();
      void submit();
    }
  };

  return (
    <div className="chat-input chat-input--compact">
      <div
        className="composer-status"
        role="region"
        aria-label="Conversation status"
        data-tone={tone}
      >
        {running ? (
          <span className="session-activity-bars" aria-hidden="true">
            <i />
            <i />
            <i />
          </span>
        ) : (
          <span className="composer-status-dot" aria-hidden="true" />
        )}
        <span className="composer-status-summary" role="status">
          {streamLine ?? summary}
        </span>
      </div>
      <ActionOutcome actionKey={composeKey} className="composer-status" />
      <ActionOutcome actionKey={actionKey.cancel(session)} className="composer-status" />
      <div className="chat-input-row">
        <textarea
          className="chat-input-field"
          aria-label="Message Mitzo"
          placeholder={
            closed ? 'This chat is closed' : steers ? 'Steer the running turn…' : 'Message Mitzo...'
          }
          rows={1}
          value={text}
          disabled={closed}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={onKeyDown}
        />
        <div className="composer-toolbar">
          <div className="composer-actions">
            {running && steers && text.trim() && (
              <button
                type="button"
                className="chat-input-btn chat-input-btn--interrupt"
                aria-label="Steer current turn"
                disabled={!canSend}
                onClick={() => void submit()}
              >
                <Icon name="interrupt" />
              </button>
            )}
            {running && (
              <button
                type="button"
                className="chat-input-btn chat-input-btn--stop"
                aria-label="Stop generation"
                title="Stop generation"
                disabled={cancelling || turnState === 'cancelling'}
                onClick={() => void cancel(session)}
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
                onClick={() => void submit()}
              >
                <Icon name="sendPrompt" />
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
});
