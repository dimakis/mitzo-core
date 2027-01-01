// The work-item service's interface, as the gateway forwards it
// (`POST /api/work/{operation}`). Derived from today's service, not invented:
// each operation is one that today's app already serves, with its input and
// its answer, and what serves it today beside it ("tool" is today's tool for
// agents, "internal route" its HTTP route for internal callers).
//
// | Operation | Today | Input | Answer |
// |---|---|---|---|
// | `items/list` | the list and search tools | `ListInput` | `{ok, items, nextCursor}` |
// | `items/get` | the item read tool and internal route | `{itemId}` | `{ok, item}` |
// | `items/edit` | the item tool's `edit` | `EditInput` | `{ok, item, update}` |
// | `items/update` | the item update tool and internal route | `UpdateInput` | `{ok, item, update}` |
// | `artifacts/find` | the artifact find tool and internal route | `{itemId, limit}` | `{ok, artifacts}` |
// | `artifacts/read` | the artifact read tool and internal route, here by range | `ReadInput` | `{ok, artifact}` |
//
// A refusal is `{ok: false, error}` with today's statuses: 400 for input it
// does not take, 404 for an item that does not exist, 409 for a change
// against a stale revision (`… item changed; …`, the message naming the
// service first), for a parent completed before its children (`Unfinished
// milestones; …`) and for a request ID reused with different input, and 503
// when its store cannot be used.
//
// A list row's `workLevel` and `childCount` are what today's page draws its
// rows from. A service from before they were added to the list leaves both
// out, and the tree then does without them.
//
// One thing is not in today's interface: `offset` and `limit` on
// `artifacts/read`. Today's read returns the whole document. The ranged read
// is the one section 3.6 of docs/app.md asks of the artifact tool (slice 16),
// in the shape of today's own paged read (`offset`, `nextOffset`).

/** Today's item states. `snoozed` is shown, never set from here. */
export const ITEM_STATES = ['active', 'acknowledged', 'snoozed', 'completed'] as const;
export type ItemState = (typeof ITEM_STATES)[number];

/** The states an update may set (today's update tool). */
export const SETTABLE_STATES = ['active', 'acknowledged', 'completed'] as const;
export type SettableState = (typeof SETTABLE_STATES)[number];

export type WorkLevel = 'outcome' | 'feature' | 'slice';

/** One row of `items/list` (today's list result). */
export interface ListItem {
  id: string;
  summary: string;
  summaryTruncated: boolean;
  status: string;
  parentId: string | null;
  updatedAt: string | null;
  effectiveDisposition: 'active' | 'archived' | 'trashed';
  /** As the item's own read gives it. Absent: the service did not say. */
  workLevel?: WorkLevel | null;
  /** The direct children the listed view would show. Absent: the service did not say. */
  childCount?: number;
}

export interface ListInput {
  query?: string;
  status?: ItemState;
  /** `null` lists the items at the top of the tree. */
  parentId?: string | null;
  view?: 'active' | 'archive' | 'trash' | 'all';
  limit?: number;
  cursor?: string;
}

export interface ListPage {
  items: ListItem[];
  nextCursor: string | null;
}

/** One progress update on an item, newest first (today keeps the last 20 in a read). */
export interface ItemUpdate {
  sessionId: string;
  requestId: string;
  note: string;
  oldStatus: string;
  status: string;
  createdAt: string;
}

/** An item, as `items/get` reads it (today's item read). */
export interface Item {
  id: string;
  workLevel: WorkLevel | null;
  summary: string;
  status: string;
  parentId: string | null;
  intent: string;
  rationale: string;
  acceptanceCriteria: string[];
  updatedAt: string;
  /** Changes whenever anything the read shows changes. Every write names it. */
  revision: string;
  children: Array<{ id: string; summary: string; status: string }>;
  updates: ItemUpdate[];
}

/** The brief fields an edit may change (today's edit input). */
export interface BriefFields {
  summary?: string;
  intent?: string;
  rationale?: string;
  acceptanceCriteria?: string[];
}

export interface EditInput extends BriefFields {
  itemId: string;
  requestId: string;
  expectedRevision: string;
  note: string;
}

export interface UpdateInput {
  itemId: string;
  requestId: string;
  expectedRevision: string;
  status?: SettableState;
  note: string;
}

/** A write's receipt: the item after it, and the update it recorded. */
export interface WriteReceipt {
  item: Item;
  update: ItemUpdate;
}

/** An artifact's metadata (today's artifact metadata). */
export interface ArtifactMeta {
  id: string;
  itemId: string;
  filename: string;
  title: string;
  revision: number;
  sha256: string;
  /** Bytes. */
  size: number;
  createdAt: string;
}

export interface ReadInput {
  id: string;
  revision?: number;
  /** The first byte to read. */
  offset?: number;
  /** The most bytes to read. */
  limit?: number;
}

/** One range of an artifact's bytes. */
export interface ArtifactRange extends ArtifactMeta {
  encoding: 'utf8' | 'base64';
  content: string;
  offset: number;
  /** Where the next range starts, or `null` when this one ends the document. */
  nextOffset: number | null;
}

/** The most documents one find lists, the latest first. */
export const ARTIFACTS_LIMIT = 100;

/** The most bytes the client asks for in one read. */
export const READ_LIMIT = 64 * 1024;
