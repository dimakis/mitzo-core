// A stopped chat: the stop's hold and what each of its commands was
// answered, in words (docs/app.md section 4.5). "Stop" is "stop talking": the
// instance stays open, so the chat says processes may still be running and
// offers "Stop everything". A stop that did not reach the kernel, or whose
// answer was lost, says "stop incomplete" and is completed from here by
// sending the same stop again; one the kernel refused needs a new stop. The
// hold lifts when the owner next writes, or here.

import { describeStop } from '../../data/chat/describe';
import { actionKey, selectChat, useChat } from '../../data/chat/store';
import { ActionOutcome } from './ActionOutcome';

export function StopStatus({ session }: { session: string }) {
  const hold = useChat((s) => s.outbox.holds[session]);
  const chat = useChat((s) => selectChat(s, session));
  // From the list's copy: the gateway says which sessions are runs.
  const run = useChat((s) => s.sessions[session]?.run?.service);
  const stopBusy = useChat((s) => s.actions[actionKey.stop(session)]?.state === 'sending');
  const liftBusy = useChat((s) => s.actions[actionKey.hold(session)]?.state === 'sending');
  const completeStop = useChat((s) => s.completeStop);
  const stop = useChat((s) => s.stop);
  const stopEverything = useChat((s) => s.stopEverything);
  const liftHold = useChat((s) => s.liftHold);
  if (!hold) return null;
  const report = describeStop(hold, chat, run);
  const state = chat?.view.state;
  // A plain stop leaves the instance open: everything can still be stopped.
  const offerEverything = !report.everything && state === 'open';
  const incomplete = report.canComplete || report.refused || !hold.recorded || hold.unconfirmed;
  return (
    <section
      className="chat-stop-status"
      aria-label="Stop"
      data-tone={incomplete ? 'warning' : undefined}
    >
      {report.lines.map((line) => (
        <p key={line} className="composer-status" role="status">
          {line}
        </p>
      ))}
      <div className="chat-stop-actions">
        {report.canComplete && (
          <button type="button" disabled={stopBusy} onClick={() => void completeStop(session)}>
            Complete the stop
          </button>
        )}
        {report.refused && (
          <button
            type="button"
            disabled={stopBusy}
            onClick={() => void (report.everything ? stopEverything(session) : stop(session))}
          >
            Stop again
          </button>
        )}
        {offerEverything && (
          <button type="button" disabled={stopBusy} onClick={() => void stopEverything(session)}>
            Stop everything
          </button>
        )}
        <button type="button" disabled={liftBusy} onClick={() => void liftHold(session)}>
          Lift the hold
        </button>
      </div>
      <ActionOutcome actionKey={actionKey.hold(session)} className="composer-status" />
    </section>
  );
}
