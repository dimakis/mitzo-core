// What runs in the chat without asking, in its settings (docs/app.md section
// 4.3): each tool the owner allowed from an approval card, and taking it
// back. The list is the kernel's. A tool leaves it when the kernel's
// `session.overrides_changed` event arrives, never at the tap.

import { actionKey, useChat } from '../../data/chat/store';

export function AllowedTools({ session, tools }: { session: string; tools: string[] }) {
  const takeBack = useChat((s) => s.takeBackTool);
  const sending = useChat((s) => s.actions[actionKey.tools(session)]?.state === 'sending');
  if (tools.length === 0) return null;
  return (
    <section className="chat-settings-group">
      <h3>Allowed in this chat</h3>
      <ul className="chat-allowed-tools">
        {tools.map((tool) => (
          <li key={tool}>
            <span>{tool}</span>
            <button
              type="button"
              aria-label={`Take back ${tool}`}
              disabled={sending}
              onClick={() => void takeBack(session, tool)}
            >
              Take back
            </button>
          </li>
        ))}
      </ul>
      <p className="chat-settings-note">
        These run here without asking, in every mode. Take one back and its next call asks again.
      </p>
    </section>
  );
}
