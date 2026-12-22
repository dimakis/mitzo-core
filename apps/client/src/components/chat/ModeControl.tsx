// The chat's mode in its header, changeable at any time (docs/app.md section
// 4.5). The control shows the kernel's mode, never the tap: choosing another
// sends one `session.set_mode`, and the header changes when the kernel's
// `session.mode_changed` event arrives. A closed or abandoned session takes no
// mode change, so it shows the mode as text.

import { modeChanging, useChat } from '../../data/chat/store';
import type { Mode, SessionState } from '../../data/chat/model';

export const MODE_NAMES: Record<Mode, string> = { ask: 'Ask', agent: 'Agent', auto: 'Auto' };
const MODES: Mode[] = ['ask', 'agent', 'auto'];

/** Whether the kernel records a mode change in this state: every state but a final one. */
export function takesModeChange(state: SessionState): boolean {
  return state !== 'closed' && state !== 'abandoned';
}

export function ModeControl({
  session,
  mode,
  state,
}: {
  session: string;
  /** The kernel's mode for the session. */
  mode: Mode;
  state: SessionState;
}) {
  const setMode = useChat((s) => s.setMode);
  // A change from here or from an approval card: one mode change at a time.
  const sending = useChat((s) => modeChanging(s, session));
  if (!takesModeChange(state)) return <span className="chat-mode">{MODE_NAMES[mode]}</span>;
  return (
    <select
      className="chat-mode chat-mode-select"
      aria-label="Mode"
      value={mode}
      disabled={sending}
      onChange={(e) => {
        const next = e.target.value as Mode;
        // The select is drawn from the kernel's mode, so it returns to it
        // until the kernel's event says otherwise.
        if (next !== mode && MODES.includes(next)) void setMode(session, next);
      }}
    >
      {MODES.map((m) => (
        <option key={m} value={m}>
          {MODE_NAMES[m]}
        </option>
      ))}
    </select>
  );
}
