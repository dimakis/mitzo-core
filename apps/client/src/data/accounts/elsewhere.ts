// "Continue on another account" (docs/app.md section 4.9): the accounts a
// chat can restart on. The choices are the picker's, for the chat's harness
// where this device knows it; the kernel checks the account and the chat's
// model again, and its refusal is shown.

import { accountChoice, type AccountChoice, type AccountView, type ManifestView } from '../open/picker';

/**
 * Every enrolled account but `current`, as it can be used for a chat on
 * `harness`. Without a known harness, an account is offered if any admitted
 * harness takes it.
 */
export function otherAccounts(
  manifests: ManifestView[],
  accounts: AccountView[],
  harness: string | undefined,
  current: string | undefined,
): AccountChoice[] {
  const known = manifests.filter((m) => m.harness === harness);
  const from = known.length > 0 ? known : manifests;
  return accounts
    .filter((a) => a.label !== current)
    .flatMap((a) => {
      const choices = from.map((m) => accountChoice(m, a));
      return choices.find((c) => c.usable) ?? choices.slice(0, 1);
    });
}
