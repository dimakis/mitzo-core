// One background run (docs/mvp.md line 6.1a): its transcript to read, with no
// composer, and what the owner can do about it: Stop, answer an approval and
// the recovery controls, the same ones the chat and Needs you have. A session
// that is not a run, or stops being one because the owner wrote in it, is a
// chat and opens as one.

import { useEffect, useMemo } from 'react';
import { Link, Navigate, useParams } from 'react-router-dom';
import { ActionOutcome } from '../components/chat/ActionOutcome';
import { ApprovalCard } from '../components/chat/ApprovalCard';
import { ChatNeedsYou } from '../components/chat/ChatNeedsYou';
import { Icon } from '../components/chat/Icon';
import { StopStatus } from '../components/chat/StopStatus';
import { Transcript } from '../components/chat/Transcript';
import { budgetText, chatStateText, relativeTime, streamText } from '../data/chat/describe';
import { chatName, pendingApprovals } from '../data/chat/model';
import { actionKey, useChat } from '../data/chat/store';
import '../styles/chat-shared.css';
import '../styles/chat.css';
import '../styles/chat-tools.css';

/** Stop, while a turn runs, and what became of it. */
function RunStop({ session }: { session: string }) {
  const turn = useChat((s) => s.sessions[session]?.view.turn?.state);
  const key = actionKey.stop(session);
  const stopping = useChat((s) => s.actions[key]?.state === 'sending');
  const stop = useChat((s) => s.stop);
  const running = turn === 'waiting' || turn === 'running' || turn === 'cancelling';
  return (
    <>
      <ActionOutcome actionKey={key} className="chat-status-message" />
      {running && (
        <div className="run-stop">
          <button
            type="button"
            className="run-stop-button"
            disabled={stopping || turn === 'cancelling'}
            onClick={() => void stop(session)}
          >
            <Icon name="stop" />
            Stop
          </button>
        </div>
      )}
    </>
  );
}

export function Run() {
  const { session = '' } = useParams();
  const openChat = useChat((s) => s.openChat);
  // The run's own events, while it is shown, as a chat's are.
  useEffect(() => openChat(session), [openChat, session]);
  const listed = useChat((s) => s.listed);
  // The list's copy has what the gateway says of the run; the transcript has its rows.
  const run = useChat((s) => s.sessions[session]);
  const transcript = useChat((s) => s.transcripts[session]?.chats.sessions[session]);
  const stream = useChat((s) => s.transcripts[session]?.stream);
  const approvals = useMemo(() => (transcript ? pendingApprovals(transcript) : []), [transcript]);
  if (run && !run.run && listed) {
    return <Navigate to={`/chats/${encodeURIComponent(session)}`} replace />;
  }
  const streamLine = stream ? streamText(stream) : null;
  // Times are as of this render; nothing ticks (FE-12).
  const now = Date.now();
  return (
    <div className="chat-page workspace-chat">
      <header className="workspace-controls">
        <div className="workspace-controls-heading">
          <Link className="chat-top-action header-action" aria-label="Back to pipelines" to="/pipelines">
            <Icon name="back" />
          </Link>
          <div className="workspace-controls-context">
            <h1 className="sr-only">Background run</h1>
            <strong className="workspace-controls-profile">
              {run ? chatName(run) : `Run ${session}`}
            </strong>
            {run && <span>{chatStateText(transcript ?? run)}</span>}
          </div>
        </div>
      </header>
      {run && (
        <p className="run-facts">
          {run.run?.service} · {budgetText(run.view)}
          {run.lastActivityAt > 0 && ` · Last active ${relativeTime(run.lastActivityAt, now)}`}
        </p>
      )}
      {streamLine && (
        <p className="chat-status-message" role="status">
          {streamLine}
        </p>
      )}
      {transcript ? (
        // A run's scroll position and folds are its own, as a chat's are.
        <Transcript key={session} session={session} items={transcript.items} />
      ) : (
        <p className="chat-empty" role="status">
          {run || !listed ? 'Loading this run…' : 'Loading this run, or it does not exist…'}
        </p>
      )}
      <ChatNeedsYou session={session} />
      {run && approvals[0] && (
        <ApprovalCard
          session={session}
          op={approvals[0]}
          count={approvals.length}
          mode={run.view.mode}
        />
      )}
      {run && <StopStatus session={session} />}
      {run && <RunStop session={session} />}
    </div>
  );
}
