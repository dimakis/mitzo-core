// The work-item service, reached through the gateway (`POST /api/work/{op}`).
// Plain requests; no React. The Work controller (`store.ts`) uses this, and
// screens use the controller. The operations and their shapes are in
// `types.ts`.

import type { Refusal, Result } from '../gateway';
import {
  ARTIFACTS_LIMIT,
  type ArtifactMeta,
  type ArtifactRange,
  type EditInput,
  type Item,
  type ListInput,
  type ListPage,
  type ReadInput,
  type UpdateInput,
  type WriteReceipt,
} from './types';

export interface WorkService {
  list(input: ListInput): Promise<Result<ListPage>>;
  get(itemId: string): Promise<Result<Item>>;
  /** Changes the brief. Refused as `changed` if `expectedRevision` is not current. */
  edit(input: EditInput): Promise<Result<WriteReceipt>>;
  /** Adds an update, and changes the state if `status` is given. Revision-checked. */
  update(input: UpdateInput): Promise<Result<WriteReceipt>>;
  artifacts(itemId: string): Promise<Result<ArtifactMeta[]>>;
  read(input: ReadInput): Promise<Result<ArtifactRange>>;
}

type Fetch = typeof fetch;

const isObject = (v: unknown): v is Record<string, unknown> =>
  typeof v === 'object' && v !== null && !Array.isArray(v);
const isString = (v: unknown): v is string => typeof v === 'string';
const isNullableString = (v: unknown): v is string | null => v === null || isString(v);
const isStrings = (v: unknown): v is string[] => Array.isArray(v) && v.every(isString);

const UNEXPECTED: Refusal = { source: 'network', code: 'unexpected_answer' };

/**
 * The refusal for a service answer that is not `ok`. Today's service names
 * its 409s by the start of the message; those are its words, not ours.
 */
export function workRefusal(status: number, body: unknown): Refusal {
  const error = isObject(body) && isString(body.error) ? body.error : undefined;
  const r = (code: string): Refusal => ({
    source: 'work',
    code,
    ...(error ? { detail: error } : {}),
  });
  if (status === 400) return r('invalid');
  if (status === 401 || status === 403) return r('credential_refused');
  if (status === 404) return r('not_found');
  if (status === 409) {
    if (error && /^\S+ item changed;/.test(error)) return r('changed');
    if (error?.startsWith('Unfinished milestones;')) return r('unfinished_children');
    if (error?.startsWith('Update request identity reused')) return r('request_reused');
    return r('refused');
  }
  if (status === 503) return r('unavailable');
  return r('refused');
}

function isListItem(v: unknown): boolean {
  return (
    isObject(v) &&
    isString(v.id) &&
    isString(v.summary) &&
    typeof v.summaryTruncated === 'boolean' &&
    isString(v.status) &&
    isNullableString(v.parentId) &&
    isNullableString(v.updatedAt) &&
    isString(v.effectiveDisposition) &&
    (v.workLevel === undefined || isNullableString(v.workLevel)) &&
    (v.childCount === undefined || typeof v.childCount === 'number')
  );
}

function isUpdate(v: unknown): boolean {
  return (
    isObject(v) &&
    isString(v.requestId) &&
    isString(v.note) &&
    isString(v.status) &&
    isString(v.createdAt)
  );
}

function isItem(v: unknown): v is Item {
  return (
    isObject(v) &&
    isString(v.id) &&
    isString(v.summary) &&
    isString(v.status) &&
    isNullableString(v.parentId) &&
    isString(v.intent) &&
    isString(v.rationale) &&
    isStrings(v.acceptanceCriteria) &&
    isString(v.revision) &&
    Array.isArray(v.children) &&
    v.children.every((c) => isObject(c) && isString(c.id) && isString(c.summary)) &&
    Array.isArray(v.updates) &&
    v.updates.every(isUpdate)
  );
}

function isMeta(v: unknown): v is ArtifactMeta {
  return (
    isObject(v) &&
    isString(v.id) &&
    isString(v.itemId) &&
    isString(v.filename) &&
    isString(v.title) &&
    typeof v.revision === 'number' &&
    typeof v.size === 'number' &&
    isString(v.sha256)
  );
}

function isRange(v: unknown): v is ArtifactRange {
  return (
    isMeta(v) &&
    isObject(v) &&
    (v.encoding === 'utf8' || v.encoding === 'base64') &&
    isString(v.content) &&
    typeof v.offset === 'number' &&
    (v.nextOffset === null || typeof v.nextOffset === 'number')
  );
}

/** The work-item service through the gateway on this page's origin. `base` is for tests. */
export function createWorkService(
  fetchImpl: Fetch = (...a) => fetch(...a),
  base = '',
): WorkService {
  async function call<T>(
    op: string,
    payload: unknown,
    take: (body: Record<string, unknown>) => T | null,
  ): Promise<Result<T>> {
    let res: Response;
    try {
      res = await fetchImpl(`${base}/api/work/${op}`, {
        method: 'POST',
        credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload),
      });
    } catch {
      return { ok: false, refusal: { source: 'network', code: 'unreachable' } };
    }
    let body: unknown = null;
    try {
      body = await res.json();
    } catch {
      body = null;
    }
    if (isObject(body) && isObject(body.gateway) && isString(body.gateway.code)) {
      return { ok: false, refusal: { source: 'gateway', code: body.gateway.code } };
    }
    if (!isObject(body)) return { ok: false, refusal: UNEXPECTED };
    if (!res.ok || body.ok !== true) {
      if (res.ok) return { ok: false, refusal: UNEXPECTED };
      return { ok: false, refusal: workRefusal(res.status, body) };
    }
    const value = take(body);
    if (value === null) {
      console.warn('[mitzo] work-item answer not understood', {
        stage: 'work_items',
        code: 'unexpected_answer',
        operation: op,
      });
      return { ok: false, refusal: UNEXPECTED };
    }
    return { ok: true, value };
  }

  const receipt = (b: Record<string, unknown>): WriteReceipt | null =>
    isItem(b.item) && isUpdate(b.update)
      ? { item: b.item, update: b.update as WriteReceipt['update'] }
      : null;

  return {
    list: (input) =>
      call('items/list', input, (b) =>
        Array.isArray(b.items) && b.items.every(isListItem) && isNullableString(b.nextCursor)
          ? { items: b.items as ListPage['items'], nextCursor: b.nextCursor }
          : null,
      ),
    get: (itemId) => call('items/get', { itemId }, (b) => (isItem(b.item) ? b.item : null)),
    edit: (input) => call('items/edit', input, receipt),
    update: (input) => call('items/update', input, receipt),
    artifacts: (itemId) =>
      call('artifacts/find', { itemId, limit: ARTIFACTS_LIMIT }, (b) =>
        Array.isArray(b.artifacts) && b.artifacts.every(isMeta) ? b.artifacts : null,
      ),
    read: (input) =>
      call('artifacts/read', input, (b) => (isRange(b.artifact) ? b.artifact : null)),
  };
}
