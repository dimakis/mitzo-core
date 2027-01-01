// What a chat is told when it opens (docs/app.md section 3.7). The gateway
// makes the text, from the owner's published knowledge and the line for a
// working copy, and gives it with its digest. The open names only the digest,
// so this device hashes the text itself: a chat is opened with a digest only
// if the text that came with it is the text it stands for.

import { openEventStream, type EventSourceFactory } from '../events';
import type { KernelStatus, Refusal, Result } from '../gateway';

/** What a chat is told, as its record says it. */
export interface Told {
  digest: string;
  /** The source revision of the owner's published knowledge. Absent: it was told none. */
  revision?: string;
  /** The kinds of its parts that this client does not know, if there are any. */
  others?: string[];
}

/** Whether a new chat is told the owner's published knowledge. */
export type Knowledge = 'latest' | 'none';

/** The kinds of part this client has words for. */
const KNOWN_PARTS: unknown[] = ['knowledge', 'working_copy'];

const refused = (refusal: Refusal) => ({ ok: false, refusal }) as const;
const UNEXPECTED = refused({ source: 'network', code: 'unexpected_answer' });

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

/** The digest of `text`, as the kernel writes one. */
async function digestOf(text: string): Promise<string> {
  const hash = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text));
  const hex = Array.from(new Uint8Array(hash), (b) => b.toString(16).padStart(2, '0'));
  return `sha256:${hex.join('')}`;
}

/**
 * The gateway's answer about a text, once the text has the digest given with
 * it. A part of a kind this client does not know is named, and no reason to
 * refuse: the gateway adds kinds.
 */
export async function checkTold(answer: unknown): Promise<Result<Told>> {
  if (
    !isObject(answer) ||
    typeof answer.digest !== 'string' ||
    typeof answer.text !== 'string' ||
    !Array.isArray(answer.parts) ||
    !answer.parts.every((p) => isObject(p) && typeof p.kind === 'string')
  ) {
    return UNEXPECTED;
  }
  const { digest, text } = answer;
  const parts = answer.parts as ({ kind: string } & Record<string, unknown>)[];
  const knowledge = parts.find((p) => p.kind === 'knowledge');
  const revision = knowledge?.revision;
  if (knowledge && typeof revision !== 'string') return UNEXPECTED;
  const others = parts.map((p) => p.kind).filter((kind) => !KNOWN_PARTS.includes(kind));
  let found: string;
  try {
    found = await digestOf(text);
  } catch (e) {
    console.warn('[mitzo] could not hash what a chat is told', {
      stage: 'instructions',
      code: 'digest_unchecked',
      error: String(e),
    });
    return refused({ source: 'device', code: 'digest_unchecked' });
  }
  if (found !== digest) {
    console.warn('[mitzo] what a chat is told does not have its digest', {
      stage: 'instructions',
      code: 'digest_mismatch',
      digest,
      found,
    });
    return refused({ source: 'device', code: 'digest_mismatch' });
  }
  return {
    ok: true,
    value: {
      digest,
      ...(typeof revision === 'string' ? { revision } : {}),
      ...(others.length > 0 ? { others } : {}),
    },
  };
}

/** A revision, short enough to read: each is a commit. */
export const shortRevision = (revision: string) => revision.slice(0, 7);

/** The longest the start of a chat's log may take to read. */
const OPENING_TIMEOUT_MS = 10_000;

/**
 * The digest `session` was opened with, from the first event of its log: a
 * long chat's screen holds only its last turns. Null if its opening carries
 * none, as those of older chats.
 */
export function readOpening(
  session: string,
  onStatus: (s: KernelStatus) => void,
  factory?: EventSourceFactory,
): Promise<Result<string | null>> {
  return new Promise((resolve) => {
    let done = false;
    let close: () => void = () => {};
    const finish = (r: Result<string | null>) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      close();
      resolve(r);
    };
    const unreachable = refused({ source: 'network', code: 'unreachable' });
    const timer = setTimeout(() => finish(unreachable), OPENING_TIMEOUT_MS);
    close = openEventStream(
      'start',
      {
        onEvent(e) {
          // A log that was rotated begins with an event of no session.
          if (e.session !== session) return;
          if (e.type !== 'session.opening') {
            finish(refused({ source: 'device', code: 'opening_not_kept' }));
            return;
          }
          const data = isObject(e.raw) && isObject(e.raw.data) ? e.raw.data : {};
          const digest = data.instructions_digest;
          finish({ ok: true, value: typeof digest === 'string' ? digest : null });
        },
        onStatus,
        onEnd(end) {
          if (end.kind === 'login') finish(refused({ source: 'gateway', code: end.code }));
          else finish(end.kind === 'refused' ? refused(end.refusal) : unreachable);
        },
      },
      factory,
      session,
    );
    // A stream that ended while it was being opened.
    if (done) close();
  });
}
