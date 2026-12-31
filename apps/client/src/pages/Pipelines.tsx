// Pipelines, first cut (docs/mvp.md line 6.1a; docs/app.md section 4.8): the
// background runs that exist today, which are the sessions a service works in
// on the kernel. Each row has the run's state, last activity and budget. The
// orchestrator's pipelines join this page when they exist.

import { useMemo } from 'react';
import { ConnectionLine, Page } from '../components/Page';
import { SessionGroups } from '../components/SessionGroups';
import { SessionRow } from '../components/SessionRow';
import { budgetText } from '../data/chat/describe';
import { groupRuns } from '../data/chat/lists';
import { useChat } from '../data/chat/store';

export function Pipelines() {
  const sessions = useChat((s) => s.sessions);
  const listed = useChat((s) => s.listed);
  const groups = useMemo(() => groupRuns(sessions), [sessions]);
  // Times are as of this render; nothing ticks (FE-12).
  const now = Date.now();
  return (
    <Page title="Pipelines" description="Background runs of services." list>
      <ConnectionLine />
      <SessionGroups
        groups={groups}
        others={{ label: 'Runs', caption: 'Background runs' }}
        closedLabel="Closed runs"
        empty={listed ? 'No background runs.' : 'Loading background runs…'}
        row={(run) => (
          <SessionRow
            key={run.view.session}
            chat={run}
            now={now}
            to={`/pipelines/${encodeURIComponent(run.view.session)}`}
            at={run.lastActivityAt}
            detail={`${run.run?.service} · ${budgetText(run.view)}`}
          />
        )}
      />
    </Page>
  );
}
