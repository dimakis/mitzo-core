// Pipelines, first cut (docs/mvp.md line 6.1a; docs/app.md section 4.8): the
// background runs that exist today, which are the sessions a service works in
// on the kernel. Each row has the run's state, last activity and budget. The
// orchestrator's pipelines join this tab when they exist.

import { useMemo, useState } from 'react';
import { SessionRow } from '../components/SessionRow';
import { MitzoBrand } from '../components/shell';
import { TabBar } from '../components/TabBar';
import { budgetText, streamText } from '../data/chat/describe';
import { groupRuns } from '../data/chat/lists';
import type { ChatSession } from '../data/chat/model';
import { useChat } from '../data/chat/store';
import { describeRefusal } from '../data/refusals';
import { useSession } from '../data/store';
import '../styles/chat-shared.css';
import '../styles/chat-list.css';

function RunRow({ run, now }: { run: ChatSession; now: number }) {
  return (
    <SessionRow
      chat={run}
      now={now}
      to={`/pipelines/${encodeURIComponent(run.view.session)}`}
      at={run.lastActivityAt}
      detail={`${run.run?.service} · ${budgetText(run.view)}`}
    />
  );
}

function Rows({ label, caption, runs, now }: {
  label: string;
  caption: string;
  runs: ChatSession[];
  now: number;
}) {
  if (runs.length === 0) return null;
  return (
    <section aria-label={label}>
      <p className="conversation-list-caption">{caption}</p>
      <div className="session-list">
        {runs.map((r) => (
          <RunRow key={r.view.session} run={r} now={now} />
        ))}
      </div>
    </section>
  );
}

export function Pipelines() {
  const sessions = useChat((s) => s.sessions);
  const listed = useChat((s) => s.listed);
  const stream = useChat((s) => s.stream);
  const kernel = useSession((s) => s.kernel);
  const [showClosed, setShowClosed] = useState(false);
  const groups = useMemo(() => groupRuns(sessions), [sessions]);
  // Times are as of this render; nothing ticks (FE-12).
  const now = Date.now();
  const line =
    streamText(stream) ??
    (kernel?.state === 'unreachable'
      ? describeRefusal({ source: 'gateway', code: kernel.code }).text
      : null);
  return (
    <div className="session-list-page workspace-page conversation-library">
      <header className="session-list-header">
        <div className="session-list-header-title">
          <MitzoBrand />
          <h1>Pipelines</h1>
        </div>
      </header>
      <TabBar />
      <div className="session-list-scroll">
        {line && (
          <p className="chat-status-message" role="status">
            {line}
          </p>
        )}
        <Rows label="Needs you" caption="Needs you" runs={groups.needsYou} now={now} />
        <Rows label="Runs" caption="Background runs" runs={groups.others} now={now} />
        {groups.needsYou.length + groups.others.length === 0 && (
          <p className="session-list-empty">
            {listed ? 'No background runs.' : 'Loading background runs…'}
          </p>
        )}
        {showClosed ? (
          <Rows label="Closed runs" caption="Closed" runs={groups.closed} now={now} />
        ) : (
          groups.closed.length > 0 && (
            <button type="button" className="session-show-closed" onClick={() => setShowClosed(true)}>
              Show closed ({groups.closed.length})
            </button>
          )
        )}
      </div>
    </div>
  );
}
