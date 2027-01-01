// A stub of the work-item service's interface (`types.ts`), in memory, for
// tests and for trying the Work tab with no service. It keeps today's rules,
// read from today's service: every write names the revision it expects and is
// refused with `Work item changed; …` if that is not current; a request ID
// seen before returns its first receipt, and is refused if its input differs;
// an item is not completed before all its descendants; a read's revision
// changes whenever anything the read shows changes.
//
// It never touches a real store. `write` is the other writer (today's app, or
// an agent) changing an item between the owner's reads.

import type {
  ArtifactMeta,
  Item,
  ItemUpdate,
  ListItem,
  WorkLevel,
  WriteReceipt,
} from './types';

export interface StubItem {
  id: string;
  summary: string;
  status?: string;
  parentId?: string | null;
  intent?: string;
  rationale?: string;
  acceptanceCriteria?: string[];
  workLevel?: WorkLevel | null;
  disposition?: 'active' | 'archived' | 'trashed';
}

export interface StubArtifact {
  id: string;
  itemId: string;
  filename: string;
  title: string;
  content: string | Uint8Array;
}

export interface StubAnswer {
  status: number;
  body: unknown;
}

interface Row {
  id: string;
  summary: string;
  status: string;
  parentId: string | null;
  intent: string;
  rationale: string;
  acceptanceCriteria: string[];
  workLevel: WorkLevel | null;
  disposition: 'active' | 'archived' | 'trashed';
  updatedAt: string;
  updates: ItemUpdate[];
}

/** 64 hex digits from a string: a stand-in for today's SHA-256, stable and not secret. */
function digest(text: string): string {
  let out = '';
  for (let seed = 0; seed < 8; seed++) {
    let h = (0x811c9dc5 ^ (seed * 0x9e3779b9)) >>> 0;
    for (let i = 0; i < text.length; i++) {
      h ^= text.charCodeAt(i);
      h = Math.imul(h, 0x01000193) >>> 0;
    }
    out += h.toString(16).padStart(8, '0');
  }
  return out;
}

const REVISION = /^[a-f0-9]{64}$/;
const isObject = (v: unknown): v is Record<string, unknown> =>
  typeof v === 'object' && v !== null && !Array.isArray(v);
const isId = (v: unknown): v is string =>
  typeof v === 'string' && v.length > 0 && v.length <= 200 && !/\s/.test(v);
const text = (v: unknown, max: number): v is string =>
  typeof v === 'string' && v.trim().length > 0 && v.length <= max;

const refuse = (status: number, error: string): StubAnswer => ({
  status,
  body: { ok: false, error },
});
const INVALID = refuse(400, 'Invalid work item input');

function toBase64(bytes: Uint8Array): string {
  let binary = '';
  for (const b of bytes) binary += String.fromCharCode(b);
  return btoa(binary);
}

export function createWorkStub(seed: { items?: StubItem[]; artifacts?: StubArtifact[] } = {}) {
  let clock = Date.UTC(2026, 11, 1);
  const now = () => new Date((clock += 1000)).toISOString();
  const rows = new Map<string, Row>();
  for (const s of seed.items ?? []) {
    rows.set(s.id, {
      id: s.id,
      summary: s.summary,
      status: s.status ?? 'active',
      parentId: s.parentId ?? null,
      intent: s.intent ?? '',
      rationale: s.rationale ?? '',
      acceptanceCriteria: s.acceptanceCriteria ?? [],
      workLevel: s.workLevel ?? null,
      disposition: s.disposition ?? 'active',
      updatedAt: now(),
      updates: [],
    });
  }
  // Every revision of each artifact, oldest first: as today, saving changed
  // content makes a new revision and the old ones stay readable.
  const artifacts = new Map<string, Array<{ meta: ArtifactMeta; bytes: Uint8Array }>>();
  function saveArtifact(a: StubArtifact) {
    const bytes = typeof a.content === 'string' ? new TextEncoder().encode(a.content) : a.content;
    const revisions = artifacts.get(a.id) ?? [];
    revisions.push({
      bytes,
      meta: {
        id: a.id,
        itemId: a.itemId,
        filename: a.filename,
        title: a.title,
        revision: revisions.length + 1,
        sha256: digest(toBase64(bytes)),
        size: bytes.length,
        createdAt: now(),
      },
    });
    artifacts.set(a.id, revisions);
  }
  for (const a of seed.artifacts ?? []) saveArtifact(a);
  const receipts = new Map<string, { inputHash: string; receipt: WriteReceipt }>();

  const children = (id: string) =>
    [...rows.values()].filter((r) => r.parentId === id).sort((a, b) => (a.id < b.id ? -1 : 1));

  function snapshot(row: Row): Item {
    const kids = children(row.id);
    const shown = {
      id: row.id,
      workLevel: row.workLevel,
      summary: row.summary,
      status: row.status,
      parentId: row.parentId,
      intent: row.intent,
      rationale: row.rationale,
      acceptanceCriteria: [...row.acceptanceCriteria],
      updatedAt: row.updatedAt,
      children: kids.map((k) => ({ id: k.id, summary: k.summary, status: k.status })),
      updates: row.updates.slice(0, 20).map((u) => ({ ...u })),
    };
    return { ...shown, revision: digest(JSON.stringify(shown)) };
  }

  function unfinished(id: string): boolean {
    return children(id).some((k) => k.status !== 'completed' || unfinished(k.id));
  }

  /** One writer for edits and updates, as today's `mutate`. */
  function mutate(
    session: string,
    op: 'edit' | 'update',
    input: Record<string, unknown>,
  ): StubAnswer {
    const itemId = input.itemId as string;
    const requestId = input.requestId as string;
    const key = `${session}\u0000${requestId}`;
    const inputHash = JSON.stringify([op, input]);
    const previous = receipts.get(key);
    if (previous) {
      if (previous.inputHash !== inputHash)
        return refuse(409, 'Update request identity reused with different input');
      return { status: 200, body: { ok: true, ...previous.receipt } };
    }
    const row = rows.get(itemId);
    if (!row) return refuse(404, 'Work item not found');
    const before = snapshot(row);
    if (before.revision !== input.expectedRevision)
      return refuse(409, 'Work item changed; read it again before updating');
    const status = op === 'update' && typeof input.status === 'string' ? input.status : row.status;
    if (status === 'completed' && unfinished(itemId))
      return refuse(409, 'Unfinished milestones; complete them before the parent');
    if (op === 'edit') {
      if (typeof input.summary === 'string') row.summary = input.summary;
      if (typeof input.intent === 'string') row.intent = input.intent;
      if (typeof input.rationale === 'string') row.rationale = input.rationale;
      if (Array.isArray(input.acceptanceCriteria))
        row.acceptanceCriteria = [...(input.acceptanceCriteria as string[])];
    }
    const at = now();
    const update: ItemUpdate = {
      sessionId: session,
      requestId,
      note: input.note as string,
      oldStatus: row.status,
      status,
      createdAt: at,
    };
    row.status = status;
    row.updatedAt = at;
    row.updates.unshift(update);
    const receipt = { item: snapshot(row), update };
    receipts.set(key, { inputHash, receipt });
    return { status: 200, body: { ok: true, ...receipt } };
  }

  function validWrite(b: Record<string, unknown>, keys: string[]): boolean {
    return (
      Object.keys(b).every((k) => keys.includes(k)) &&
      isId(b.itemId) &&
      isId(b.requestId) &&
      typeof b.expectedRevision === 'string' &&
      REVISION.test(b.expectedRevision) &&
      text(b.note, 4000)
    );
  }

  const ops: Record<string, (b: Record<string, unknown>, session: string) => StubAnswer> = {
    'items/list'(b) {
      const allowed = ['query', 'status', 'parentId', 'view', 'limit', 'cursor'];
      if (!Object.keys(b).every((k) => allowed.includes(k))) return INVALID;
      const view = (b.view as string | undefined) ?? 'active';
      const limit = (b.limit as number | undefined) ?? 20;
      if (!['active', 'archive', 'trash', 'all'].includes(view)) return INVALID;
      if (!Number.isInteger(limit) || limit < 1 || limit > 100) return INVALID;
      const query = typeof b.query === 'string' ? b.query.trim().toLowerCase() : '';
      const wanted = { active: 'active', archive: 'archived', trash: 'trashed' }[
        view as 'active' | 'archive' | 'trash'
      ];
      const listed = (r: Row) => view === 'all' || r.disposition === wanted;
      const selected = [...rows.values()]
        .sort((a, c) => (a.id < c.id ? -1 : 1))
        .filter(
          (r) =>
            r.id > ((b.cursor as string | undefined) ?? '') &&
            (!query ||
              [r.summary, r.intent, r.rationale, ...r.acceptanceCriteria].some((t) =>
                t.toLowerCase().includes(query),
              )) &&
            (b.status === undefined || r.status === b.status) &&
            (!('parentId' in b) || r.parentId === b.parentId) &&
            listed(r),
        );
      const items: ListItem[] = selected.slice(0, limit).map((r) => ({
        id: r.id,
        summary: r.summary.slice(0, 240),
        summaryTruncated: r.summary.length > 240,
        status: r.status,
        parentId: r.parentId,
        updatedAt: r.updatedAt,
        effectiveDisposition: r.disposition,
        workLevel: r.workLevel,
        childCount: children(r.id).filter(listed).length,
      }));
      return {
        status: 200,
        body: {
          ok: true,
          items,
          nextCursor: selected.length > limit ? items[items.length - 1].id : null,
        },
      };
    },
    'items/get'(b) {
      if (!isId(b.itemId) || Object.keys(b).length !== 1) return INVALID;
      const row = rows.get(b.itemId);
      return row
        ? { status: 200, body: { ok: true, item: snapshot(row) } }
        : refuse(404, 'Work item not found');
    },
    'items/edit'(b, session) {
      const fields = ['summary', 'intent', 'rationale', 'acceptanceCriteria'];
      if (
        !validWrite(b, ['itemId', 'requestId', 'expectedRevision', 'note', ...fields]) ||
        !fields.some((f) => b[f] !== undefined) ||
        (b.summary !== undefined && !text(b.summary, 240)) ||
        (b.intent !== undefined && !text(b.intent, 8000)) ||
        (b.rationale !== undefined && !text(b.rationale, 8000)) ||
        (b.acceptanceCriteria !== undefined &&
          !(
            Array.isArray(b.acceptanceCriteria) &&
            b.acceptanceCriteria.length >= 1 &&
            b.acceptanceCriteria.length <= 30 &&
            b.acceptanceCriteria.every((c) => text(c, 2000))
          ))
      )
        return INVALID;
      return mutate(session, 'edit', b);
    },
    'items/update'(b, session) {
      if (
        !validWrite(b, ['itemId', 'requestId', 'expectedRevision', 'note', 'status']) ||
        (b.status !== undefined && !['active', 'acknowledged', 'completed'].includes(b.status as string))
      )
        return INVALID;
      return mutate(session, 'update', b);
    },
    'artifacts/find'(b) {
      if (b.itemId !== undefined && !isId(b.itemId)) return INVALID;
      const limit = (b.limit as number | undefined) ?? 20;
      // The latest revision of each, as today's find lists them.
      const list = [...artifacts.values()]
        .map((revisions) => revisions[revisions.length - 1].meta)
        .filter((m) => b.itemId === undefined || m.itemId === b.itemId)
        .slice(0, limit);
      return { status: 200, body: { ok: true, artifacts: list } };
    },
    'artifacts/read'(b) {
      if (!isId(b.id)) return refuse(400, 'Invalid artifact input');
      const revisions = artifacts.get(b.id) ?? [];
      const found =
        b.revision === undefined
          ? revisions[revisions.length - 1]
          : revisions.find((r) => r.meta.revision === b.revision);
      if (!found) return refuse(404, 'Artifact not found');
      const size = found.bytes.length;
      const offset = (b.offset as number | undefined) ?? 0;
      const limit = (b.limit as number | undefined) ?? size;
      if (!Number.isInteger(offset) || offset < 0 || offset > size || !Number.isInteger(limit) || limit < 1)
        return refuse(400, 'Invalid artifact input');
      const end = Math.min(size, offset + limit);
      const chunk = found.bytes.slice(offset, end);
      let encoding: 'utf8' | 'base64' = 'utf8';
      let content: string;
      try {
        content = new TextDecoder('utf-8', { fatal: true }).decode(chunk);
      } catch {
        encoding = 'base64';
        content = toBase64(chunk);
      }
      return {
        status: 200,
        body: {
          ok: true,
          artifact: { ...found.meta, encoding, content, offset, nextOffset: end < size ? end : null },
        },
      };
    },
  };

  const stub = {
    /** Every request the stub answered, in order. */
    calls: [] as Array<{ op: string; body: unknown }>,
    /** While set, every operation answers as today's service does when its store fails. */
    unavailable: false,
    /** Answers one request, as the service would. `session` is the writer. */
    handle(op: string, body: unknown, session = 'gateway'): StubAnswer {
      stub.calls.push({ op, body });
      if (stub.unavailable) return refuse(503, 'Work item service unavailable');
      const handler = Object.hasOwn(ops, op) ? ops[op] : undefined;
      if (!handler) return refuse(404, 'Not found');
      if (!isObject(body)) return INVALID;
      return handler(body, session);
    },
    /** The current read of an item, as any reader would see it. */
    read(itemId: string): Item {
      const row = rows.get(itemId);
      if (!row) throw new Error(`no stub item ${itemId}`);
      return snapshot(row);
    },
    /** Another writer (today's app, an agent) changes an item, with its own revision check. */
    write: {
      edit(itemId: string, fields: Record<string, unknown>, note = 'Edited elsewhere') {
        return stub.handle(
          'items/edit',
          { itemId, requestId: `other-${clock}`, expectedRevision: stub.read(itemId).revision, note, ...fields },
          'today',
        );
      },
      update(itemId: string, note: string, status?: string) {
        return stub.handle(
          'items/update',
          {
            itemId,
            requestId: `other-${clock}`,
            expectedRevision: stub.read(itemId).revision,
            note,
            ...(status ? { status } : {}),
          },
          'today',
        );
      },
      /** Saves a document: a new artifact, or a new revision of one. */
      saveArtifact,
      /** Removes a document with all its revisions (its item trashed, say). */
      removeArtifact(id: string) {
        artifacts.delete(id);
      },
    },
  };
  return stub;
}

export type WorkStub = ReturnType<typeof createWorkStub>;

/**
 * A `fetch` that answers `POST /api/work/{op}` from the stub, as the gateway
 * forwards it: the service's status and body, unchanged.
 */
export function stubFetch(stub: WorkStub): typeof fetch {
  return async (input, init) => {
    const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
    const path = new URL(url, 'http://localhost').pathname;
    const prefix = '/api/work/';
    if (!path.startsWith(prefix) || init?.method !== 'POST') {
      return new Response(JSON.stringify({ gateway: { code: 'bad_request' } }), { status: 400 });
    }
    let body: unknown;
    try {
      body = JSON.parse(String(init.body));
    } catch {
      body = null;
    }
    const answer = stub.handle(path.slice(prefix.length), body);
    return new Response(JSON.stringify(answer.body), {
      status: answer.status,
      headers: { 'Content-Type': 'application/json' },
    });
  };
}
