// Adding an API key from this device (docs/app.md section 4.9;
// docs/harnesses.md section 5.8; apps/gateway `add_key` module).
//
// The key goes from the field to the gateway in one request and is nowhere
// else: not in a store, the device's storage, a URL, the console or a
// message. So this is not a command. The client's command path keeps what it
// sends, to send it again after a lost answer, and nothing here may.
//
// A lost answer is not a refusal. The key may have been saved, and only
// reading the accounts settles it (`readAccounts` in `store.ts`).

import { callGateway, type Refusal } from '../gateway';
import { useSession } from '../store';

const PATH = '/api/accounts/add-key';

/** The header the gateway takes a form's one-use token in. */
const FORM_HEADER = 'x-mitzo-form';

/**
 * How long an answer is waited for. The gateway can take a minute: 30 seconds
 * to connect to the kernel and 30 for its answer (`LONGEST_CALL` in
 * apps/gateway). The rest is for its own record and the network.
 */
export const ANSWER_MS = 90_000;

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

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

/** The kernel's refusals after which nothing is saved. `store_unknown` is not one. */
const NOT_SAVED = new Set(['invalid', 'forbidden', 'label_in_use', 'store_failed']);

/** What a gateway's or the kernel's answer to the submit means. */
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
  if (isObject(body.gateway) && typeof body.gateway.code === 'string') {
    const code = body.gateway.code;
    // Of the gateway's own refusals only this one leaves it open.
    return code === 'outcome_unknown'
      ? { state: 'unknown' }
      : { state: 'not_sent', refusal: { source: 'gateway', code } };
  }
  return { state: 'unknown' };
}

/** What happened, for the console. Never the name, the kind or the key. */
function report(stage: string, code: string) {
  console.warn('[mitzo] adding a key did not succeed', { stage, code });
}

function notSent(refusal: Refusal): AddKeyAnswer {
  report('add_key', refusal.code);
  if (
    refusal.source === 'gateway' &&
    (refusal.code === 'not_signed_in' || refusal.code === 'login_expired')
  ) {
    useSession.getState().loginEnded(refusal);
  }
  return { state: 'not_sent', refusal };
}

/**
 * Hands `value` to the gateway, once: it is never sent again, whatever comes
 * back. The gateway first gives this page a token for one submit; with no
 * connection that fails, and the key has gone nowhere.
 */
export async function addKey(
  label: string,
  kind: KeyKind,
  value: string,
  fetchImpl: typeof fetch = (...a) => fetch(...a),
): Promise<AddKeyAnswer> {
  const form = await callGateway(PATH, { method: 'GET', cache: 'no-store' }, { fetchImpl });
  if (!form.ok) return notSent(form.refusal);
  const token = isObject(form.value) ? form.value.form : undefined;
  if (typeof token !== 'string') return notSent({ source: 'network', code: 'unexpected_answer' });

  const late = new AbortController();
  const timer = setTimeout(() => late.abort(), ANSWER_MS);
  let answer: AddKeyAnswer;
  try {
    const res = await fetchImpl(PATH, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', [FORM_HEADER]: token },
      body: JSON.stringify({ label, kind, value }),
      cache: 'no-store',
      credentials: 'same-origin',
      redirect: 'error',
      referrerPolicy: 'no-referrer',
      signal: late.signal,
    });
    answer = read(res.ok, await res.json());
  } catch {
    // The answer was lost or cannot be read. The cause is not kept: it could
    // quote what was sent.
    answer = { state: 'unknown' };
  } finally {
    clearTimeout(timer);
  }
  if (answer.state === 'not_sent') return notSent(answer.refusal);
  if (answer.state === 'refused') report('add_key', answer.code);
  if (answer.state === 'unknown') report('add_key', 'outcome_unknown');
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
