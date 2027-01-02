// The account and model picker (docs/app.md section 4.9). It shows what the
// kernel reports and decides nothing itself: the harnesses are the admitted
// manifests, the accounts are the enrolled ones with their state, and the
// models for an account are exactly its manifest's list for the account's
// kind. Nothing here is a list of the application's own.
//
// The views are the kernel's current-state reads `manifests.list` and
// `accounts.list` (schemas/client/v1/state-methods.schema.json).

/** `tool_view`: one Mitzo tool of a manifest's table. */
export interface ToolView {
  name: string;
  class: 'read_only' | 'effectful';
  /** When the policy asks about it beyond its class. An open set: a newer kernel may know more. */
  mark: string;
  opens_session: boolean;
}

/** `manifest_view`: one admitted launch manifest. */
export interface ManifestView {
  harness: string;
  capabilities: {
    interrupt_stops_tools: boolean;
    steering: boolean;
    resume_across_accounts: boolean;
  };
  /** The credential kinds it may be opened with, each with its models. */
  accounts: Record<string, string[]>;
  /** Its Mitzo tools. Absent from a kernel before contract revision 33. */
  tools?: ToolView[];
}

/**
 * Whether the owner may allow `tool` in a chat (`POL-override`): it changes
 * something, and its mark is one an override is known to settle. Every
 * admitted manifest that has the tool must say so, since a chat names its
 * manifest by digest only. Where nothing says so it is not offered.
 */
export function mayBeAllowed(manifests: readonly ManifestView[], tool: string): boolean {
  const found = manifests.flatMap((m) => m.tools?.filter((t) => t.name === tool) ?? []);
  return (
    found.length > 0 &&
    found.every(
      (t) =>
        t.class === 'effectful' &&
        !t.opens_session &&
        (t.mark === 'none' || t.mark === 'asks_until_allowed'),
    )
  );
}

/** `account_view`: one enrolled credential. Never the secret. */
export interface AccountView {
  label: string;
  kind: string;
  state: 'usable' | 'expired' | 'refused' | 'not_enrolled';
  /** Row B3's reason, when expired or refused. */
  reason?: string;
  expiry?: number;
  renews: boolean;
  /** When it was added, in milliseconds since the Unix epoch, if the custodian knows. */
  added_at?: number;
  /** Which way: with the command at the Mac, or from a signed-in device. */
  added_by?: 'mac' | 'client';
}

/** One account as the picker offers it for one harness. */
export interface AccountChoice {
  label: string;
  kind: string;
  /** Whether it can be chosen for this harness now. */
  usable: boolean;
  /** Why not, in words, when it cannot. */
  why?: string;
  /** What the owner can do about it, when there is something. */
  next?: string;
  /** The models the manifest allows for its kind; empty when it cannot be chosen. */
  models: string[];
}

/** One harness as the picker offers it. */
export interface HarnessChoice {
  harness: string;
  capabilities: ManifestView['capabilities'];
  accounts: AccountChoice[];
  /** Kinds the manifest allows that no enrolled account has. */
  kindsWithoutAccount: string[];
}

/** Row B3's reasons, for people. */
const UPSTREAM: Record<string, string> = {
  credential_refused: 'the provider refused its credential',
  permission_refused: 'the provider refused it permission',
  credential_expired: 'its credential expired',
  limit_reached: 'it reached its provider’s limit',
};

function upstream(reason: string | undefined): string {
  if (!reason) return '';
  return `: ${UPSTREAM[reason] ?? reason}`;
}

/** The account kinds, for people. An open set: an unknown kind shows as it is. */
export function kindName(kind: string): string {
  // docs/harnesses.md section 5's kinds.
  const names: Record<string, string> = {
    'anthropic-api-key': 'Anthropic API key',
    'anthropic-oauth': 'Claude subscription',
    'openai-api-key': 'OpenAI API key',
    'chatgpt-oauth': 'ChatGPT subscription',
  };
  return names[kind] ?? kind;
}

/** How `account` can be used with `manifest`. */
export function accountChoice(manifest: ManifestView, account: AccountView): AccountChoice {
  const base = { label: account.label, kind: account.kind };
  const models = manifest.accounts[account.kind];
  if (models === undefined) {
    return {
      ...base,
      usable: false,
      why: `${manifest.harness} does not take ${kindName(account.kind)} accounts.`,
      models: [],
    };
  }
  switch (account.state) {
    case 'expired':
      return {
        ...base,
        usable: false,
        why: `Expired${upstream(account.reason)}. Nothing renews it.`,
        next: 'Sign in again.',
        models: [],
      };
    case 'refused':
      return {
        ...base,
        usable: false,
        why: `Refused${upstream(account.reason)}.`,
        next: 'Check the account, or enrol it again.',
        models: [],
      };
    case 'not_enrolled':
      return {
        ...base,
        usable: false,
        why: 'Not enrolled.',
        next: 'Enrol it on the Mac.',
        models: [],
      };
    case 'usable':
      break;
    default:
      // A state from a newer kernel: shown, and not offered.
      return { ...base, usable: false, why: `State “${String(account.state)}”.`, models: [] };
  }
  if (models.length === 0) {
    return {
      ...base,
      usable: false,
      why: `${manifest.harness} has no model admitted for ${kindName(account.kind)} accounts.`,
      models: [],
    };
  }
  return { ...base, usable: true, models: [...models] };
}

/** The picker: each admitted harness, in the kernel's order, with every account. */
export function pickerChoices(manifests: ManifestView[], accounts: AccountView[]): HarnessChoice[] {
  return manifests.map((m) => ({
    harness: m.harness,
    capabilities: m.capabilities,
    accounts: accounts.map((a) => accountChoice(m, a)),
    kindsWithoutAccount: Object.keys(m.accounts).filter(
      (k) => !accounts.some((a) => a.kind === k),
    ),
  }));
}

/** A control a harness may lack (section 4.9's closed list, as the manifest states it). */
export type Capability = keyof ManifestView['capabilities'];

/** Why a control is not offered, when the harness lacks its capability. */
export const MISSING_CAPABILITY: Record<Capability, string> = {
  steering:
    'This chat’s harness cannot be steered: a message written during a turn waits for the next one.',
  interrupt_stops_tools:
    'On this chat’s harness, stopping ends the agent and leaves a running command’s outcome unknown.',
  resume_across_accounts:
    'This chat’s harness cannot resume its saved state on another account; it would start fresh.',
};
