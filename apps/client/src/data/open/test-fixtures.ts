// The kernel's current-state views for the open sheet's tests, in the wire's
// shape (schemas/client/v1/state-methods.schema.json). Labels are made up.

import type { AccountView, ManifestView } from './picker';

export const CLAUDE: ManifestView = {
  harness: 'claude-code',
  capabilities: { interrupt_stops_tools: true, steering: true, resume_across_accounts: false },
  accounts: {
    'anthropic-api-key': ['model-large', 'model-small'],
    'anthropic-oauth': ['model-large'],
  },
};

export const CODEX: ManifestView = {
  harness: 'codex',
  capabilities: { interrupt_stops_tools: false, steering: false, resume_across_accounts: false },
  accounts: { 'openai-api-key': ['model-o'] },
};

export const ACCOUNTS: AccountView[] = [
  { label: 'work-key', kind: 'anthropic-api-key', state: 'usable', renews: false },
  {
    label: 'subscription',
    kind: 'anthropic-oauth',
    state: 'expired',
    reason: 'credential_expired',
    expiry: 1_796_000_000_000,
    renews: false,
  },
  {
    label: 'old-key',
    kind: 'anthropic-api-key',
    state: 'refused',
    reason: 'credential_refused',
    renews: false,
  },
  { label: 'openai', kind: 'openai-api-key', state: 'usable', renews: false },
];

export const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });

/** The gateway's answer to `session.open`, admitted as `session`. */
export const opened = (session: string, command = 'c') =>
  json(200, {
    result: {
      answer: 'admitted',
      receipt: { command, step: 9, admitted: { result: 'opened', session } },
    },
  });
