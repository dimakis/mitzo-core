// Adding an API key from this device (docs/app.md section 4.9;
// docs/harnesses.md section 5.8; apps/gateway `add_key` module).
//
// The key goes to the gateway once, as every secret does (`secrets/send.ts`).
//
// A lost answer is not a refusal. The key may have been saved, and only
// reading the accounts settles it (`readAccounts` in `store.ts`).

import { callGateway, type Refusal } from '../gateway';
import { isObject, reportSend, sendOnce } from '../secrets/send';

const PATH = '/api/accounts/add-key';

/** The kinds a device may add (`account.add_key`). */
export const KEY_KINDS = ['anthropic-api-key', 'openai-api-key'] as const;

export type KeyKind = (typeof KEY_KINDS)[number];

export type AddKeyAnswer =
  /** Saved. `ready` is whether a chat opened now can use it. */
  | { state: 'added'; ready: boolean }
  /** The kernel refused it, and nothing was saved. */
  | { state: 'refused'; code: string; member?: string }
  /** It never reached the kernel. */
  | { state: 'not_sent'; refusal: Refusal }
  /** It may have been saved. */
  | { state: 'unknown' };

/** The kernel's refusals after which nothing is saved. `store_unknown` is not one. */
const NOT_SAVED = new Set(['invalid', 'forbidden', 'label_in_use', 'store_failed']);

/** What the kernel's answer to the submit means. */
function read(ok: boolean, body: unknown): AddKeyAnswer {
  if (!isObject(body)) return { state: 'unknown' };
  if (ok) {
    return isObject(body.result) && typeof body.result.ready === 'boolean'
      ? { state: 'added', ready: body.result.ready }
      : { state: 'unknown' };
  }
  if (isObject(body.refused) && typeof body.refused.code === 'string') {
    const { code, member } = body.refused;
    if (!NOT_SAVED.has(code)) return { state: 'unknown' };
    return { state: 'refused', code, ...(typeof member === 'string' ? { member } : {}) };
  }
  return { state: 'unknown' };
}

/** Hands `value` to the gateway, once, to be saved as the account `label`. */
export async function addKey(
  label: string,
  kind: KeyKind,
  value: string,
  fetchImpl?: typeof fetch,
): Promise<AddKeyAnswer> {
  const sent = await sendOnce('add_key', PATH, { label, kind, value }, fetchImpl);
  if (sent.state === 'not_sent') return sent;
  const answer: AddKeyAnswer =
    sent.state === 'answered' ? read(sent.ok, sent.body) : { state: 'unknown' };
  if (answer.state === 'refused') reportSend('add_key', answer.code);
  if (answer.state === 'unknown') reportSend('add_key', 'outcome_unknown');
  return answer;
}

/** The kinds that an admitted harness takes, or null if they could not be read. */
export async function kindsTaken(): Promise<Set<string> | null> {
  const r = await callGateway('/api/manifests', { method: 'GET' }, { read: true });
  const result = r.ok && isObject(r.value) ? r.value.result : undefined;
  const manifests = isObject(result) ? result.manifests : undefined;
  if (!Array.isArray(manifests)) {
    console.warn('[mitzo] manifests read failed', {
      stage: 'add_key_kinds',
      code: r.ok ? 'unexpected_answer' : r.refusal.code,
    });
    return null;
  }
  return new Set(
    manifests.flatMap((m) => (isObject(m) && isObject(m.accounts) ? Object.keys(m.accounts) : [])),
  );
}

/** What is wrong with an account's name, in words, or null. */
export function labelProblem(label: string, taken: string[]): string | null {
  if (/^sk-/i.test(label)) return 'That looks like a key. Give the account a name of your own.';
  if (label.length > 64) return 'Use 64 characters or fewer.';
  if (!/^[A-Za-z0-9_-][A-Za-z0-9._-]*$/.test(label)) {
    return 'Use letters, digits, dots, dashes and underscores, with no space, and don’t start with a dot.';
  }
  if (taken.includes(label)) return 'That name is taken. Choose another.';
  return null;
}
