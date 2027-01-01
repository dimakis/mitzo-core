// The chat's mode, changeable at any time (docs/app.md section 4.5), as
// today's components/PermissionModePicker.tsx. In an open chat the control
// shows the kernel's mode, never the tap: choosing another sends one
// `session.set_mode`, and the control changes when the kernel's
// `session.mode_changed` event arrives.

import { modeChanging, useChat } from '../../data/chat/store';
import type { Mode, SessionState } from '../../data/chat/model';

export const MODE_NAMES: Record<Mode, string> = { ask: 'Ask', agent: 'Agent', auto: 'Auto' };
const MODES: Mode[] = ['ask', 'agent', 'auto'];

/** The kernel's policy table (crates/kernel/src/policy.rs), as today's app words its own. */
const DESCRIPTIONS: Record<Mode, string> = {
  ask: 'Reads allowed. File edits, commands and tools that change things ask for approval.',
  agent: 'File edits allowed. Commands and tools that change things ask for approval.',
  auto: 'File edits and commands allowed. Tools that always ask still do.',
};

/** Whether the kernel records a mode change in this state: every state but a final one. */
export function takesModeChange(state: SessionState): boolean {
  return state !== 'closed' && state !== 'abandoned';
}

export function ModePills({
  mode,
  disabled,
  onChange,
}: {
  mode: Mode;
  disabled: boolean;
  onChange: (mode: Mode) => void;
}) {
  return (
    <>
      <div className="mode-pills" role="group" aria-label="Mode">
        {MODES.map((m) => (
          <button
            key={m}
            type="button"
            className={`mode-pill${mode === m ? ' mode-pill--active' : ''}`}
            aria-pressed={mode === m}
            title={DESCRIPTIONS[m]}
            disabled={disabled}
            onClick={() => {
              if (m !== mode) onChange(m);
            }}
          >
            {MODE_NAMES[m]}
          </button>
        ))}
      </div>
      <p className="chat-settings-note">{DESCRIPTIONS[mode]}</p>
    </>
  );
}

export function ModeControl({
  session,
  mode,
}: {
  session: string;
  /** The kernel's mode for the session. */
  mode: Mode;
}) {
  const setMode = useChat((s) => s.setMode);
  // A change from here or from an approval card: one mode change at a time.
  const sending = useChat((s) => modeChanging(s, session));
  return <ModePills mode={mode} disabled={sending} onChange={(m) => void setMode(session, m)} />;
}
