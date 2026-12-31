// Closing the chat, in its settings (docs/app.md section 8.2; MVP 1 line 3.7).
// It discards work, so it takes two taps: "Close chat" asks, and "Close the
// chat" sends one `session.close` at the session's revision. The screen shows
// "Closed" from the kernel's event, never from the answer; the header shows a
// refusal or an uncertain answer in words, as every action's is.

import { useState } from 'react';
import { actionKey, useChat } from '../../data/chat/store';
import type { SessionState } from '../../data/chat/model';

/** Whether a close can still change anything: every state but a final one. */
export function takesClose(state: SessionState): boolean {
  return state !== 'closed' && state !== 'abandoned';
}

export function CloseChat({ session, state }: { session: string; state: SessionState }) {
  const [asking, setAsking] = useState(false);
  const close = useChat((s) => s.close);
  const sending = useChat((s) => s.actions[actionKey.close(session)]?.state === 'sending');
  if (!takesClose(state)) return null;
  if (!asking) {
    return (
      <button type="button" className="chat-close-button" onClick={() => setAsking(true)}>
        Close chat
      </button>
    );
  }
  return (
    <section className="chat-close-confirm" aria-label="Close the chat">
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
            setAsking(false);
            void close(session);
          }}
        >
          Close the chat
        </button>
        <button type="button" onClick={() => setAsking(false)}>
          Keep it
        </button>
      </div>
    </section>
  );
}
