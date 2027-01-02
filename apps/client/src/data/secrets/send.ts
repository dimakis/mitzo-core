// Sending a key, a token or a password to the gateway: the one way for every
// form that takes one (docs/harnesses.md section 5.8). Today that is a model
// account's key (`data/accounts/add-key.ts`).
//
// The secret goes from the field to the gateway in one request and is nowhere
// else: not in a store, the device's storage, a URL, the console or a
// message. So this is not a command. The client's command path keeps what it
// sends, to send it again after a lost answer, and nothing here may.
//
// A lost answer is not a refusal. What was sent may have been saved, and only
// reading what is there now settles it.

import { callGateway, type Refusal } from '../gateway';
import { useSession } from '../store';

/** The header the gateway takes a form's one-use token in. */
const FORM_HEADER = 'x-mitzo-form';

/**
 * How long an answer is waited for. The gateway can take a minute: 30 seconds
 * to connect to the kernel and 30 for its answer (`LONGEST_CALL` in
 * apps/gateway). The rest is for its own record and the network.
 */
export const ANSWER_MS = 90_000;

export type Sent =
  /** An answer came, which the caller reads. `ok` is whether its status says success. */
  | { state: 'answered'; ok: boolean; body: unknown }
  /** It went no further than the gateway. */
  | { state: 'not_sent'; refusal: Refusal }
  /** It may have been saved. */
  | { state: 'lost' };

export function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

/** What happened, for the console. Never anything of what was sent. */
export function reportSend(stage: string, code: string) {
  console.warn('[mitzo] a form with a secret did not succeed', { stage, code });
}

function notSent(stage: string, refusal: Refusal): Sent {
  reportSend(stage, refusal.code);
  if (
    refusal.source === 'gateway' &&
    (refusal.code === 'not_signed_in' || refusal.code === 'login_expired')
  ) {
    useSession.getState().loginEnded(refusal);
  }
  return { state: 'not_sent', refusal };
}

/**
 * Hands `body` to the gateway at `path`, once: it is never sent again,
 * whatever comes back. The gateway first gives this page a token for one
 * submit; with no connection that fails, and nothing has gone anywhere.
 * `stage` names the form in the console.
 */
export async function sendOnce(
  stage: string,
  path: string,
  body: Record<string, unknown>,
  fetchImpl: typeof fetch = (...a) => fetch(...a),
): Promise<Sent> {
  const form = await callGateway(path, { method: 'GET', cache: 'no-store' }, { fetchImpl });
  if (!form.ok) return notSent(stage, form.refusal);
  const token = isObject(form.value) ? form.value.form : undefined;
  if (typeof token !== 'string') {
    return notSent(stage, { source: 'network', code: 'unexpected_answer' });
  }

  const late = new AbortController();
  const timer = setTimeout(() => late.abort(), ANSWER_MS);
  let ok: boolean;
  let answer: unknown;
  try {
    const res = await fetchImpl(path, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', [FORM_HEADER]: token },
      body: JSON.stringify(body),
      cache: 'no-store',
      credentials: 'same-origin',
      redirect: 'error',
      referrerPolicy: 'no-referrer',
      signal: late.signal,
    });
    ok = res.ok;
    answer = await res.json();
  } catch {
    // The answer was lost or cannot be read. The cause is not kept: it could
    // quote what was sent.
    return { state: 'lost' };
  } finally {
    clearTimeout(timer);
  }
  const gateway = !ok && isObject(answer) ? answer.gateway : undefined;
  if (isObject(gateway) && typeof gateway.code === 'string') {
    // Of the gateway's own refusals only this one leaves it open.
    return gateway.code === 'outcome_unknown'
      ? { state: 'lost' }
      : notSent(stage, { source: 'gateway', code: gateway.code });
  }
  return { state: 'answered', ok, body: answer };
}
