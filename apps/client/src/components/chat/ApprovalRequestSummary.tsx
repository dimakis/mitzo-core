// What an approval asks for, from today's components/ApprovalRequestSummary.tsx
// and lib/approval-presentation.ts: a shell command as its command and
// directory, the agent's reason named as the agent's, never set as the app's
// own words, and the whole request under "Request details". The details start
// open unless everything in the request is already shown above them, so an
// argument this version does not know is never folded away.

import { asText } from './toolText';

const FACTS: Record<string, string> = {
  command: 'Command',
  cmd: 'Command',
  cwd: 'Directory',
  workdir: 'Directory',
};

const FOLDED_COMMAND = 320;

export interface Presentation {
  facts: { label: string; value: string }[];
  /** Everything in the request is in the facts. */
  complete: boolean;
}

export function presentApproval(tool: string, args: unknown): Presentation {
  const none: Presentation = { facts: [], complete: false };
  if (tool !== 'Bash' || typeof args !== 'object' || args === null || Array.isArray(args)) {
    return none;
  }
  const facts: Presentation['facts'] = [];
  let reason: string | undefined;
  let complete = true;
  for (const [key, value] of Object.entries(args)) {
    if (typeof value !== 'string' || !value) complete = false;
    else if (Object.hasOwn(FACTS, key)) facts.push({ label: FACTS[key], value });
    else if (key === 'reason') reason = value;
    else complete = false;
  }
  facts.sort((a, b) => a.label.localeCompare(b.label));
  if (reason) facts.push({ label: "Agent's reason", value: reason });
  // A long command is cut above, so the details below show it whole.
  complete &&= facts.every((f) => f.value.length <= FOLDED_COMMAND);
  return { facts, complete: complete && facts.some((f) => f.label === 'Command') };
}

export function ApprovalRequestSummary({ tool, args }: { tool: string; args: unknown }) {
  const { facts, complete } = presentApproval(tool, args);
  return (
    <>
      {facts.length > 0 && (
        <dl className="approval-request-facts">
          {facts.map((fact) => (
            <div key={`${fact.label}:${fact.value}`}>
              <dt>{fact.label}</dt>
              <dd>
                {fact.value.length > FOLDED_COMMAND ? (
                  <details>
                    <summary>
                      Full {fact.label.toLowerCase()} · {fact.value.split('\n')[0].slice(0, 160)}…
                    </summary>
                    <pre className="perm-banner-input">{fact.value}</pre>
                  </details>
                ) : (
                  fact.value
                )}
              </dd>
            </div>
          ))}
        </dl>
      )}
      <details className="approval-request-details" open={!complete}>
        <summary>Request details</summary>
        <pre className="perm-banner-input">
          {args === undefined ? '(arguments not shown to this reader)' : asText(args)}
        </pre>
      </details>
    </>
  );
}
