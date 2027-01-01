// The Work tab's controller: the tree, search, open items, writes and
// artifact reads, separate from every component. Screens select from it and
// call its actions; they never call the gateway (FE-01, FE-20).
//
// Work items are read on demand and are not a feed (docs/app.md 3.3), and
// nothing polls (FE-12). A screen is read when it is opened, again when the
// page comes back into view (`revalidate`), and after each write. A change
// made by another writer is shown when a read finds a new revision, naming
// what changed. A write names the revision on the screen; if the item moved
// on, the service refuses it, the item is read again, the change is shown,
// and the owner's change is kept to apply again. Nothing is overwritten.

import { create } from 'zustand';
import type { Refusal } from '../gateway';
import { createWorkService, type WorkService } from './service';
import {
  READ_LIMIT,
  type ArtifactMeta,
  type BriefFields,
  type EditInput,
  type Item,
  type ListItem,
  type SettableState,
  type UpdateInput,
} from './types';

/** The key of the tree's top level in `branches`. */
export const ROOT = '';

export interface Branch {
  state: 'loading' | 'ready' | 'failed';
  items: ListItem[];
  nextCursor: string | null;
  refusal?: Refusal;
}

/** The views of an item's page. */
export type Tab = 'Overview' | 'Work' | 'Materials';

/** A write the owner made from an item's page, and where it stands. */
export interface Write {
  kind: 'edit' | 'update';
  input: EditInput | UpdateInput;
  /**
   * `sending`; `uncertain` (no answer: it may or may not have happened, and
   * is sent again unchanged, with the same request ID); `refused`;
   * `conflict` (the item changed first: nothing was written).
   */
  state: 'sending' | 'uncertain' | 'refused' | 'conflict';
  refusal?: Refusal;
}

export interface Page {
  state: 'loading' | 'ready' | 'failed';
  item?: Item;
  refusal?: Refusal;
  /** What another writer changed since the owner last saw the item. */
  changed?: string[];
  write?: Write;
}

export interface ArtifactList {
  state: 'loading' | 'ready' | 'failed';
  list: ArtifactMeta[];
  refusal?: Refusal;
}

/** An artifact being read, range by range. */
export interface Reader {
  meta: ArtifactMeta;
  state: 'loading' | 'ready' | 'failed';
  text: string;
  /** Bytes read so far. */
  read: number;
  nextOffset: number | null;
  /** The document is not UTF-8 text. */
  binary: boolean;
  refusal?: Refusal;
}

export interface WorkState {
  branches: Record<string, Branch>;
  expanded: Record<string, boolean>;
  query: string;
  search: Branch | null;
  /** How far down the tree was when the owner left it. */
  treeTop: number;
  /** The view each item was last left in, until the app is closed. */
  tabs: Record<string, Tab>;
  pages: Record<string, Page>;
  artifacts: Record<string, ArtifactList>;
  readers: Record<string, Reader>;

  /** Reads one level of the tree; `more` reads its next page. */
  loadBranch(parentId: string | null, more?: boolean): Promise<void>;
  /**
   * Reads the tree, or the part of it under one item: what is not read yet,
   * else again every level on screen.
   */
  readTree(parentId: string | null): Promise<void>;
  toggle(id: string): void;
  /** Closes every row of the tree, or of the part under one item. */
  collapseAll(parentId: string | null): void;
  leaveTree(top: number): void;
  setTab(itemId: string, tab: Tab): void;
  setQuery(query: string): Promise<void>;
  searchMore(): Promise<void>;
  /** Reads an item and its artifacts. */
  open(itemId: string): Promise<void>;
  /**
   * Reads again what one screen shows: the tree's visible levels or the
   * search, or one item, its artifacts and the child work read with it.
   */
  revalidate(screen: Screen): Promise<void>;
  /**
   * Changes the brief. `baseRevision` is the revision the owner's draft
   * started from, so a newer read never carries an old draft over another
   * writer's change.
   */
  edit(itemId: string, fields: BriefFields, note: string, baseRevision: string): Promise<boolean>;
  update(
    itemId: string,
    note: string,
    status: SettableState | undefined,
    baseRevision: string,
  ): Promise<boolean>;
  /** Sends an uncertain write again, unchanged. */
  resend(itemId: string): Promise<boolean>;
  /** Applies a write refused for a conflict to the item as it is now. */
  reapply(itemId: string): Promise<boolean>;
  dismissWrite(itemId: string): void;
  dismissChanged(itemId: string): void;
  openArtifact(meta: ArtifactMeta): Promise<void>;
  readMore(artifactId: string): Promise<void>;
  closeArtifact(artifactId: string): void;
}

/** What a screen shows, for `revalidate`. */
export type Screen = { kind: 'tree' } | { kind: 'item'; itemId: string };

const LABELS: Array<[keyof Item, string]> = [
  ['summary', 'Title'],
  ['status', 'State'],
  ['intent', 'Brief'],
  ['rationale', 'Why this matters'],
  ['acceptanceCriteria', 'Done when'],
  ['children', 'Child work'],
  ['updates', 'Updates'],
  ['parentId', 'Parent'],
  ['workLevel', 'Level'],
];

/** The parts of an item that differ between two reads. */
export function changedParts(before: Item, after: Item): string[] {
  return LABELS.filter(([k]) => JSON.stringify(before[k]) !== JSON.stringify(after[k])).map(
    ([, label]) => label,
  );
}

/** A refusal after which the write may or may not have happened. */
function uncertain(r: Refusal): boolean {
  return (
    (r.source === 'network' && (r.code === 'unreachable' || r.code === 'unexpected_answer')) ||
    (r.source === 'gateway' && r.code === 'outcome_unknown')
  );
}

function requestId(): string {
  return crypto.randomUUID();
}

function toBytes(encoding: 'utf8' | 'base64', content: string): Uint8Array {
  if (encoding === 'utf8') return new TextEncoder().encode(content);
  const binary = atob(content);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
  return out;
}

export function createWorkStore(service: WorkService = createWorkService()) {
  // A streaming decoder for each artifact being read, so a character cut
  // between two ranges is joined. Not state: nothing renders from it.
  const decoders = new Map<string, { decoder: TextDecoder }>();

  return create<WorkState>()((set, get) => {
    const setPage = (itemId: string, patch: Partial<Page>) =>
      set((s) => ({ pages: { ...s.pages, [itemId]: { ...s.pages[itemId], ...patch } as Page } }));

    // Answers about one item are applied in the order their requests were
    // made: each read or write takes the next number for its item, and a read
    // whose number has been passed by a later read or write is dropped. So an
    // older read never replaces a write's newer receipt.
    const issued = new Map<string, number>();
    const next = (itemId: string) => {
      const n = (issued.get(itemId) ?? 0) + 1;
      issued.set(itemId, n);
      return n;
    };

    /** Reads an item and keeps what another writer changed since it was shown. */
    async function readItem(itemId: string): Promise<Item | null> {
      const n = next(itemId);
      if (!get().pages[itemId]) setPage(itemId, { state: 'loading' });
      const r = await service.get(itemId);
      if (issued.get(itemId) !== n) return null;
      if (!r.ok) {
        setPage(itemId, { state: 'failed', refusal: r.refusal });
        return null;
      }
      const page = get().pages[itemId];
      const shown = page?.item;
      const changed =
        shown && shown.revision !== r.value.revision
          ? [...new Set([...(page?.changed ?? []), ...changedParts(shown, r.value)])]
          : page?.changed;
      setPage(itemId, { state: 'ready', item: r.value, refusal: undefined, changed });
      return r.value;
    }

    /**
     * One level of the tree and those under it: the ones on screen (each
     * expanded row's, under an expanded row), or `all` that have been read.
     */
    function levelsFrom(key: string, all = false, out: string[] = []): string[] {
      const { branches, expanded } = get();
      if (out.includes(key)) return out;
      out.push(key);
      for (const item of branches[key]?.items ?? []) {
        if (expanded[item.id] || (all && branches[item.id])) levelsFrom(item.id, all, out);
      }
      return out;
    }

    const reread = (levels: string[]) => Promise.all(levels.map((key) => rereadLevel(key)));

    async function loadArtifacts(itemId: string) {
      const current = get().artifacts[itemId];
      set((s) => ({
        artifacts: {
          ...s.artifacts,
          [itemId]: { state: 'loading', list: current?.list ?? [] },
        },
      }));
      const r = await service.artifacts(itemId);
      set((s) => ({
        artifacts: {
          ...s.artifacts,
          [itemId]: r.ok
            ? { state: 'ready', list: r.value }
            : { state: 'failed', list: current?.list ?? [], refusal: r.refusal },
        },
      }));
    }

    async function send(itemId: string, write: Write): Promise<boolean> {
      setPage(itemId, { write: { ...write, state: 'sending', refusal: undefined } });
      // Any read already on its way is now older than this write.
      next(itemId);
      const r =
        write.kind === 'edit'
          ? await service.edit(write.input as EditInput)
          : await service.update(write.input as UpdateInput);
      if (r.ok) {
        // The receipt is the item after the owner's own write: not news.
        setPage(itemId, { state: 'ready', item: r.value.item, write: undefined });
        return true;
      }
      if (r.refusal.source === 'work' && r.refusal.code === 'changed') {
        setPage(itemId, { write: { ...write, state: 'conflict', refusal: r.refusal } });
        await readItem(itemId);
        return false;
      }
      setPage(itemId, {
        write: { ...write, state: uncertain(r.refusal) ? 'uncertain' : 'refused', refusal: r.refusal },
      });
      return false;
    }

    async function list(parentId: string | null, cursor?: string) {
      return service.list({ parentId, limit: 100, ...(cursor ? { cursor } : {}) });
    }

    // The same ordering for each level of the tree: only the latest read of
    // a level, a first page, a "Show more" or a re-read, is applied.
    const levelTurns = new Map<string, number>();
    const nextLevelTurn = (key: string) => {
      const n = (levelTurns.get(key) ?? 0) + 1;
      levelTurns.set(key, n);
      return n;
    };

    /**
     * Reads a level again as far as it had been read, page by page, so rows
     * loaded with "Show more" stay on screen.
     */
    async function rereadLevel(key: string) {
      const current = get().branches[key];
      if (!current || current.state === 'loading') return;
      const parentId = key === ROOT ? null : key;
      const turn = nextLevelTurn(key);
      const items: ListItem[] = [];
      let cursor: string | undefined;
      let nextCursor: string | null = null;
      do {
        const r = await list(parentId, cursor);
        if (levelTurns.get(key) !== turn) return;
        if (!r.ok) {
          set((s) => ({
            branches: { ...s.branches, [key]: { ...current, state: 'failed', refusal: r.refusal } },
          }));
          return;
        }
        items.push(...r.value.items);
        nextCursor = r.value.nextCursor;
        cursor = nextCursor ?? undefined;
      } while (nextCursor && items.length < current.items.length);
      set((s) => ({ branches: { ...s.branches, [key]: { state: 'ready', items, nextCursor } } }));
    }

    return {
      branches: {},
      expanded: {},
      query: '',
      search: null,
      treeTop: 0,
      tabs: {},
      pages: {},
      artifacts: {},
      readers: {},

      async loadBranch(parentId, more = false) {
        const key = parentId ?? ROOT;
        const current = get().branches[key];
        const cursor = more ? (current?.nextCursor ?? undefined) : undefined;
        if (more && !cursor) return;
        const turn = nextLevelTurn(key);
        set((s) => ({
          branches: {
            ...s.branches,
            [key]: { state: 'loading', items: current?.items ?? [], nextCursor: current?.nextCursor ?? null },
          },
        }));
        const r = await list(parentId, cursor);
        // A later read of this level owns it now.
        if (levelTurns.get(key) !== turn) return;
        set((s) => ({
          branches: {
            ...s.branches,
            [key]: r.ok
              ? {
                  state: 'ready',
                  items: more ? [...(current?.items ?? []), ...r.value.items] : r.value.items,
                  nextCursor: r.value.nextCursor,
                }
              : {
                  state: 'failed',
                  items: current?.items ?? [],
                  nextCursor: current?.nextCursor ?? null,
                  refusal: r.refusal,
                },
          },
        }));
      },

      async readTree(parentId) {
        const key = parentId ?? ROOT;
        if (get().branches[key]) await reread(levelsFrom(key));
        else await get().loadBranch(parentId);
      },

      toggle(id) {
        const open = !get().expanded[id];
        set((s) => ({ expanded: { ...s.expanded, [id]: open } }));
        if (open && !get().branches[id]) void get().loadBranch(id);
      },

      collapseAll(parentId) {
        const closed = new Set(
          parentId === null ? Object.keys(get().expanded) : levelsFrom(parentId, true).slice(1),
        );
        set((s) => ({
          expanded: Object.fromEntries(Object.entries(s.expanded).filter(([id]) => !closed.has(id))),
        }));
      },

      leaveTree(top) {
        set({ treeTop: top });
      },

      setTab(itemId, tab) {
        set((s) => ({ tabs: { ...s.tabs, [itemId]: tab } }));
      },

      async setQuery(query) {
        set({ query });
        const q = query.trim();
        if (!q) {
          set({ search: null });
          return;
        }
        set((s) => ({ search: { state: 'loading', items: s.search?.items ?? [], nextCursor: null } }));
        const r = await service.list({ query: q, limit: 20 });
        // An answer for a query the owner has since changed is dropped.
        if (get().query.trim() !== q) return;
        set({
          search: r.ok
            ? { state: 'ready', items: r.value.items, nextCursor: r.value.nextCursor }
            : { state: 'failed', items: [], nextCursor: null, refusal: r.refusal },
        });
      },

      async searchMore() {
        const q = get().query.trim();
        const current = get().search;
        if (!q || !current?.nextCursor) return;
        set({ search: { ...current, state: 'loading' } });
        const r = await service.list({ query: q, limit: 20, cursor: current.nextCursor });
        if (get().query.trim() !== q) return;
        set({
          search: r.ok
            ? { state: 'ready', items: [...current.items, ...r.value.items], nextCursor: r.value.nextCursor }
            : { ...current, state: 'failed', refusal: r.refusal },
        });
      },

      async open(itemId) {
        await Promise.all([readItem(itemId), loadArtifacts(itemId)]);
      },

      async revalidate(screen) {
        if (screen.kind === 'tree') {
          const { query, search, expanded } = get();
          if (!query.trim()) return get().readTree(null);
          const open = (search?.items ?? []).filter((item) => expanded[item.id]);
          const levels = new Set(open.flatMap((item) => levelsFrom(item.id)));
          await Promise.all([get().setQuery(query), reread([...levels])]);
          return;
        }
        const page = get().pages[screen.itemId];
        // A page still loading, or with the owner's write in flight, is read
        // when that answer arrives; reading it now could only be older.
        if (!page || page.state === 'loading' || page.write?.state === 'sending') return;
        await Promise.all([
          readItem(screen.itemId),
          loadArtifacts(screen.itemId),
          reread(levelsFrom(screen.itemId)),
        ]);
      },

      async edit(itemId, fields, note, baseRevision) {
        if (!get().pages[itemId]?.item) return false;
        return send(itemId, {
          kind: 'edit',
          state: 'sending',
          input: { itemId, requestId: requestId(), expectedRevision: baseRevision, note, ...fields },
        });
      },

      async update(itemId, note, status, baseRevision) {
        if (!get().pages[itemId]?.item) return false;
        return send(itemId, {
          kind: 'update',
          state: 'sending',
          input: {
            itemId,
            requestId: requestId(),
            expectedRevision: baseRevision,
            note,
            ...(status ? { status } : {}),
          },
        });
      },

      async resend(itemId) {
        const write = get().pages[itemId]?.write;
        if (!write || write.state !== 'uncertain') return false;
        return send(itemId, write);
      },

      async reapply(itemId) {
        const page = get().pages[itemId];
        const write = page?.write;
        if (!write || write.state !== 'conflict' || !page.item) return false;
        // A new request: the expected revision is part of its input, and a
        // request ID is never reused with different input.
        return send(itemId, {
          ...write,
          input: { ...write.input, requestId: requestId(), expectedRevision: page.item.revision },
        });
      },

      dismissWrite(itemId) {
        setPage(itemId, { write: undefined });
      },

      dismissChanged(itemId) {
        setPage(itemId, { changed: undefined });
      },

      async openArtifact(meta) {
        // A new opening: answers to the previous one are dropped (readMore compares).
        decoders.set(meta.id, { decoder: new TextDecoder('utf-8', { fatal: true }) });
        set((s) => ({
          readers: {
            ...s.readers,
            [meta.id]: { meta, state: 'ready', text: '', read: 0, nextOffset: 0, binary: false },
          },
        }));
        await get().readMore(meta.id);
      },

      async readMore(artifactId) {
        const reader = get().readers[artifactId];
        if (!reader || reader.nextOffset === null || reader.state === 'loading') return;
        const opening = decoders.get(artifactId);
        if (!opening) return;
        const setReader = (patch: Partial<Reader>) =>
          set((s) => ({ readers: { ...s.readers, [artifactId]: { ...s.readers[artifactId], ...patch } } }));
        setReader({ state: 'loading', refusal: undefined });
        // Every range is of the revision first listed, so the pieces are of one document.
        const r = await service.read({
          id: artifactId,
          revision: reader.meta.revision,
          offset: reader.nextOffset,
          limit: READ_LIMIT,
        });
        // The document was opened again meanwhile (perhaps at a newer
        // revision): this answer belongs to the earlier opening.
        if (decoders.get(artifactId) !== opening) return;
        if (!r.ok) {
          if (r.refusal.source === 'work' && r.refusal.code === 'not_found') {
            // The revision being read is gone (a newer one replaced it, or the
            // document was removed). The item is fine: list its documents again.
            setReader({ state: 'failed', refusal: { ...r.refusal, code: 'artifact_not_found' } });
            void loadArtifacts(reader.meta.itemId);
            return;
          }
          setReader({ state: 'failed', refusal: r.refusal });
          return;
        }
        if (r.value.offset !== reader.nextOffset) {
          console.warn('[mitzo] artifact range out of order', {
            stage: 'artifact_read',
            code: 'range_mismatch',
            artifactId,
          });
          setReader({ state: 'failed', refusal: { source: 'network', code: 'unexpected_answer' } });
          return;
        }
        const bytes = toBytes(r.value.encoding, r.value.content);
        const last = r.value.nextOffset === null;
        let text = reader.text;
        let binary = reader.binary;
        if (!binary) {
          try {
            text += opening.decoder.decode(bytes, { stream: !last });
          } catch {
            binary = true;
            text = '';
          }
        }
        setReader({
          state: 'ready',
          text,
          binary,
          read: reader.read + bytes.length,
          nextOffset: r.value.nextOffset,
        });
      },

      closeArtifact(artifactId) {
        // A range still on its way is dropped (readMore compares).
        decoders.delete(artifactId);
        set((s) => ({
          readers: Object.fromEntries(Object.entries(s.readers).filter(([id]) => id !== artifactId)),
        }));
      },
    };
  });
}

export type WorkStore = ReturnType<typeof createWorkStore>;

/** The app's Work controller. */
export const useWork = createWorkStore();
