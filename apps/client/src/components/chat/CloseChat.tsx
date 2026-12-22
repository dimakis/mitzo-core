// Closing the chat from its screen (docs/app.md section 8.2; MVP 1 line 3.7).
// It discards work, so it takes two taps: "Close" asks, and "Close the chat"
// sends one `session.close` at the session's revision. The screen shows
// "Closed" from the kernel's event, never from the answer; a refusal or an
// uncertain answer is shown in words, as every action's is.

import { useState } from 'react';
import { actionKey, useChat } from '../../data/chat/store';
import type { SessionState } from '../../data/chat/model';
import { ActionOutcome } from './ActionOutcome';

/** Whether a close can still change anything: every state but a final one. */
export function takesClose(state: SessionState): boolean {
  return state !== 'closed' && state !== 'abandoned';
}

/** The header's "Close" button; it opens the confirmation below the header. */
export function CloseButton({
  state,
  asking,
  onAsk,
}: {
  state: SessionState;
  asking: boolean;
  onAsk: () => void;
}) {
  if (!takesClose(state)) return null;
  return (
    <button
      type="button"
      className="chat-close-button"
      aria-expanded={asking}
      aria-controls="chat-close-confirm"
      onClick={onAsk}
    >
      Close
    </button>
  );
}

/** The confirmation, and what became of the close. */
export function CloseConfirm({
  session,
  state,
  asking,
  onDone,
}: {
  session: string;
  state: SessionState;
  asking: boolean;
  onDone: () => void;
}) {
  const key = actionKey.close(session);
  const close = useChat((s) => s.close);
  const sending = useChat((s) => s.actions[key]?.state === 'sending');
  return (
    <>
      {asking && takesClose(state) && (
        <section id="chat-close-confirm" className="chat-close-confirm" aria-label="Close the chat">
          <p>
            Close this chat? A running turn is cancelled, the agent is stopped, and the chat takes no
            more messages.
          </p>
          <div className="chat-close-actions">
            <button
              type="button"
              className="chat-close-confirm-btn"
              disabled={sending}
              onClick={() => {
                onDone();
                void close(session);
              }}
            >
              Close the chat
            </button>
            <button type="button" onClick={onDone}>
              Keep it
            </button>
          </div>
        </section>
      )}
      <ActionOutcome actionKey={key} className="chat-status-message" />
    </>
  );
}

/** The two halves share whether the owner is being asked. */
/**
 * Whether the owner is being asked to close this chat, and the two actions.
 * The question belongs to the chat it was asked on: the chat page stays
 * mounted when the route moves to another chat, so the open question is
 * kept by session and is never shown on a chat the owner did not choose.
 */
export function useCloseAsk(session: string): [boolean, () => void, () => void] {
  const [askingFor, setAskingFor] = useState<string | null>(null);
  return [
    askingFor === session,
    () => setAskingFor((a) => (a === session ? null : session)),
    () => setAskingFor(null),
  ];
}
