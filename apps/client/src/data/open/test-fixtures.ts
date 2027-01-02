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

/** A made-up revision of the owner's published knowledge, and one before it. */
export const REVISION = '5e1f7ab2'.repeat(5);
export const EARLIER_REVISION = 'c40d93e6'.repeat(5);

/** What a device asks for when it asks what a new chat is told. */
export interface Ask {
  working_copy: boolean;
  knowledge: string;
}

/** The gateway's answer to `POST /api/instructions`, with a made-up text. */
export async function told(ask: Ask, revision = REVISION) {
  const parts: { kind: string; revision?: string }[] = [];
  const texts: string[] = [];
  if (ask.knowledge === 'latest') {
    parts.push({ kind: 'knowledge', revision });
    texts.push(`From revision ${revision} of a made-up publication.`);
  }
  if (ask.working_copy) {
    parts.push({ kind: 'working_copy' });
    texts.push('Read AGENTS.md first.');
  }
  const text = texts.join('\n\n');
  const hash = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text));
  const hex = Array.from(new Uint8Array(hash), (b) => b.toString(16).padStart(2, '0'));
  return { digest: `sha256:${hex.join('')}`, text, parts };
}

/** The digests of two such texts: `EARLIER_REVISION` with a working copy, and none at all. */
export const EARLIER_DIGEST =
  'sha256:9b76060d073184dab3d5784893bb3294f6e21e3af278a0b567d33a4989c5bf30';
export const NOTHING_DIGEST =
  'sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855';
