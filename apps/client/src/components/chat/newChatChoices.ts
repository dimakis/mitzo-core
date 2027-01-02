// What a new chat opens with. The owner picks an account, and the agent that
// runs it follows from the account's kind: the kernel's manifests say which
// takes which (data/open/picker.ts). A pick is never replaced by another
// unasked: one that can no longer be used is said, and the owner picks again.

import { useMemo } from 'react';
import { create } from 'zustand';
import { kindName, pickerChoices, type AccountView, type ManifestView } from '../../data/open/picker';
import type { Knowledge } from '../../data/open/instructions';
import { DEFAULT_BUDGET, useOpen, type Mode, type Source } from '../../data/open/store';

/** An agent that can run an account, and its models for it. */
interface Route {
  harness: string;
  models: string[];
}

/** An enrolled account. One with no route cannot be used, and says why. */
export interface Offer {
  label: string;
  kind: string;
  routes: Route[];
  why?: string;
}

/** Every enrolled account once, in the kernel's order. */
export function accountOffers(manifests: ManifestView[], accounts: AccountView[]): Offer[] {
  const harnesses = pickerChoices(manifests, accounts);
  return accounts.map(({ label, kind }, i) => {
    const routes = harnesses
      .filter((h) => h.accounts[i].usable)
      .map((h) => ({ harness: h.harness, models: h.accounts[i].models }));
    if (routes.length > 0) return { label, kind, routes };
    // An agent that takes its kind knows what is wrong with the account itself.
    const at = manifests.findIndex((m) => m.accounts[kind] !== undefined);
    const said = harnesses[at]?.accounts[i];
    const why = said
      ? [said.why, said.next].filter(Boolean).join(' ')
      : `No agent on the Mac runs ${kindName(kind)} accounts.`;
    return { label, kind, routes, why };
  });
}

const HARNESS_NAMES: Record<string, string> = { 'claude-code': 'Claude', codex: 'Codex' };

/** A harness by today's name for its agent software. An unknown one shows as it is. */
export const harnessName = (harness: string) => HARNESS_NAMES[harness] ?? harness;

/** What the owner picked. Without a pick, the first that can be used. */
export interface Picks {
  account?: string;
  harness?: string;
  model?: string;
  mode: Mode;
  /** As typed. */
  budget: string;
  /** A configured repository's name, or empty for none. */
  repository: string;
  /** Without the owner's knowledge only if they chose that, for this one chat. */
  knowledge: Knowledge;
}

const DEFAULTS: Picks = {
  account: undefined,
  harness: undefined,
  model: undefined,
  mode: 'agent',
  budget: String(DEFAULT_BUDGET),
  repository: '',
  knowledge: 'latest',
};

/** The picks, kept with the unsent message while the owner is on another screen. */
export const usePicks = create<Picks>(() => DEFAULTS);

export const pick = (change: Partial<Picks>) => usePicks.setState(change);
export const forgetPicks = () => usePicks.setState(DEFAULTS);

/** The picks over what is offered now. What is missing cannot be used. */
export function resolvePicks(offers: Offer[], repositories: Source<string[]>, picks: Picks) {
  const wanted = <T,>(all: T[], name: string | undefined, of: (one: T) => string) =>
    name === undefined ? all[0] : all.find((one) => of(one) === name);
  const account = wanted(
    offers.filter((o) => o.routes.length > 0),
    picks.account,
    (o) => o.label,
  );
  const route = wanted(account?.routes ?? [], picks.harness, (r) => r.harness);
  const model = wanted(route?.models ?? [], picks.model, (m) => m);
  const budget = Number(picks.budget);
  return {
    account,
    route,
    model,
    budget: Number.isSafeInteger(budget) && budget > 0 ? budget : undefined,
    // Until the list is read, the gateway is what says whether it has it.
    repository:
      picks.repository &&
      repositories.state === 'loaded' &&
      !repositories.value.includes(picks.repository)
        ? undefined
        : picks.repository,
  };
}

/** What a new chat would open with now: the same for its settings and its composer. */
export function useNewChat() {
  const manifests = useOpen((s) => s.manifests);
  const accounts = useOpen((s) => s.accounts);
  const repositories = useOpen((s) => s.repositories);
  const knowledge = useOpen((s) => s.knowledge);
  const picks = usePicks();
  const offers = useMemo(
    () =>
      manifests.state === 'loaded' && accounts.state === 'loaded'
        ? accountOffers(manifests.value, accounts.value)
        : [],
    [manifests, accounts],
  );
  const read: Source<unknown> = manifests.state === 'failed' ? manifests : accounts;
  return {
    picks,
    offers,
    chosen: resolvePicks(offers, repositories, picks),
    loading: [manifests, accounts, ...(picks.knowledge === 'latest' ? [knowledge] : [])].some(
      (s) => s.state === 'loading' || s.state === 'idle',
    ),
    /** What the accounts are read from: the one that failed, if either did. */
    read,
    repositories,
    knowledge,
  };
}
