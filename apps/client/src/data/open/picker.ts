// The account and model picker (docs/app.md section 4.9). It shows what the
// kernel reports and decides nothing itself: the harnesses are the admitted
// manifests, the accounts are the enrolled ones with their state, and the
// models for an account are exactly its manifest's list for the account's
// kind. Nothing here is a list of the application's own.
//
// The views are the kernel's current-state reads `manifests.list` and
// `accounts.list` (schemas/client/v1/state-methods.schema.json).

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
}

/** `account_view`: one enrolled credential. Never the secret. */
export interface AccountView {
  label: string;
  /** Left out only for a file that can't be used, when it doesn't say or the kernel doesn't know it. */
  kind?: string;
  /** The last two are for an account whose saved file can't be used (kernel 4.3, `ENROL-unreadable`). */
  state: 'usable' | 'expired' | 'refused' | 'not_enrolled' | 'unreadable' | 'unknown';
  /** Row B3's reason, when expired or refused; the file's, when unreadable or unknown. */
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
  kind?: string;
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

/** Why an account's saved file can't be used, for people. */
const FILE_REASONS: Record<string, string> = {
  damaged: 'Its saved file is damaged.',
  exposed: 'Other users of the Mac can open its saved file. Treat the key as leaked.',
  newer: 'A newer version of Mitzo saved it, and this one can’t read it.',
  read_failed: 'Its saved file can’t be read just now.',
};

/** Whether `account`'s saved file can't be used, and so nothing starts on it. */
export function fileUnusable(account: AccountView): boolean {
  return account.state === 'unreadable' || account.state === 'unknown';
}

/** Why `account`'s saved file can't be used. */
export function fileReason(account: AccountView): string {
  return FILE_REASONS[account.reason ?? ''] ?? 'Its saved file can’t be used.';
}

/** The account kinds, for people. An open set: an unknown kind shows as it is. */
export function kindName(kind: string | undefined): string {
  if (kind === undefined) return 'Kind not known';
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
  // First: such an account may have no kind to go by.
  if (fileUnusable(account)) {
    return { ...base, usable: false, why: fileReason(account), models: [] };
  }
  const models = account.kind === undefined ? undefined : manifest.accounts[account.kind];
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
