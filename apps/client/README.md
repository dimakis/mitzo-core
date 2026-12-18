# mitzo-client

The application's client: today's Mitzo web frontend (React 19, Vite,
TypeScript, Zustand), ported into this repository on a new data layer over the
gateway (`apps/gateway`). The gateway serves the built client from its own
origin (`client_dir` in its configuration).

It has the app shell, the sign-in screen, and the chat screens on a phone:
the chat list, a chat (its transcript, writing and steering, Stop, and
approvals), and opening a chat (the sheet, the account and model picker, and
a working copy of its own). And the Work tab (slice 3, below).

## Layout

| Path | What |
|---|---|
| `src/data/` | The data layer. No components. `gateway.ts` (plain requests), `events.ts` (the kernel's events by cursor), `refusals.ts` (display text), `store.ts` (sign-in state) |
| `src/data/chat/` | The chat controller. `model.ts` folds the kernel's events into each session's view and transcript, `store.ts` follows the event stream and sends the owner's commands, `describe.ts` gives the words for states and reasons |
| `src/data/open/` | Opening a chat. `picker.ts` turns the kernel's admitted manifests and enrolled accounts into the picker's choices, each unusable account with its reason; `store.ts` reads them, asks the gateway for a working copy, makes the `session.open`, and says which capabilities a chat's harness lacks |
| `src/data/work/` | The Work tab's data layer: `types.ts` (the work-item service's interface), `service.ts` (its requests through the gateway), `store.ts` (the one Work controller), `stub.ts` (the service's stub, for tests and by-hand runs) |
| `src/components/`, `src/pages/` | Screens. They read the stores and call their actions; they never call the gateway or open a stream themselves |
| `src/styles/` | `tokens.css` (the design system, unchanged), `base.css` (the shell and sign-in), and one sheet per chat screen plus `chat-shared.css`, each loaded with its screen, and `work.css` with the Work screens |

## How the chats are read

The controller opens one event stream from `start` while the device is
signed in, and folds every event into the chats. A stream that closes is
opened again after the last cursor it folded, so nothing is missed or folded
twice. The session view has the members of the kernel's `session_view`
(`sessions.list`), so the list can read that instead once the gateway
serves it.

Commands carry the owner and generation from `/api/me` and the identifiers
from the events. A command whose answer was lost is sent again unchanged,
with the same ID, only when the owner asks ("Send again").

Not here yet: the gateway's outbox and holds (messages waiting behind a
pending steer, Stop's hold, "Stop everything"), changing
the mode, paging a long chat backwards, and a desktop shell.

## Rules for porting a screen

From the frontend audit of today's app:

- Carry only the CSS rules and files the screen uses (FE-07, FE-19). Each
  screen brings its own styles; nothing is loaded for a screen that is not
  shown (FE-09).
- No HTTP polling (FE-12). State comes from the kernel's events after a
  cursor, and from command receipts.
- The data layer stays out of components, so a screen has one controller and
  can have a phone and a desktop shell over it (FE-01, FE-20).
- Every refusal code and reason in the kernel's closed lists has display text;
  an unknown event type is shown as unknown and reported, never a crash.
  `src/data/closed-lists.test.ts` checks the lists against
  `schemas/client/v1` and the gateway's codes.
- Strip anything private as it is ported: this repository is public.

## Commands

```
npm ci
npm run dev        # Vite, proxying /api to a gateway on loopback (MITZO_GATEWAY_URL)
npm test           # vitest
npm run typecheck
npm run build      # dist/, for the gateway's client_dir
```

`NOTICE` records the ported code's origin and licence.

## The Work tab

`/work` (the tree, with search) and `/work/ITEM` (an item's page), ported
from today's outcomes tree and item workspace (docs/app.md 4.7, slice 3).
They read and write work items through the gateway's pass-through,
`POST /api/work/{operation}`, to the work-item service. The operations, their
shapes and where each comes from in today's service are listed at the top of
`src/data/work/types.ts`; one, the ranged artifact read, is not in today's
service yet (below).

- **Read on demand, never polled.** A level of the tree is read when it is
  opened; an item's page when it is opened; everything on screen again when
  the page comes back into view (focus, or the tab becoming visible), only
  what that screen shows (the tree's visible levels or the search; or the
  item and its documents); and an item after each write. Answers about an
  item apply in the order they were asked, so an older read never replaces
  a newer write. A read that finds a new revision names what another writer
  changed.
- **Every write names the revision its form started from.** If the item moved on, the
  service refuses it and nothing is written; the item is read again, the
  page says what changed, and the owner's change is kept to apply to the new
  version or discard. Applying it again is a new request against the new
  revision.
- **A lost answer is not a failure.** A write whose answer did not arrive is
  shown as maybe saved and is sent again unchanged, with the same request ID,
  so the service applies it once.
- **A long artifact is read by range**, 64 KB at a time, every range of the
  revision first listed, and joined with a streaming decoder.

### In CI

`src/pages/work-screens.test.tsx` runs slice 3's acceptance tests against
`src/data/work/stub.ts`, an in-memory stub of the service that keeps today's
rules (revision checks, request-ID receipts, children completed before their
parent). It never touches a real store. The gateway's side, against a stub
service on loopback, is in `apps/gateway/src/tests/work.rs`.

### By hand, against the stub

```
node --experimental-strip-types scripts/work-stub.mjs 3100   # in memory
```

Give the gateway `"work_items": {"url": "http://127.0.0.1:3100/svc",
"credential_file": "FILE"}`, with `FILE` (mode 600) holding `stub-token`, run
the gateway with `client_dir` set to a fresh `npm run build`, sign in, and
open `/work`. To see the acceptance tests: open an item, edit its brief,
and before saving change the same item with `curl` against the stub (read it
for its `revision`, then `POST /svc/items/edit` with that revision and a new
`requestId`); saving shows the change and overwrites nothing. Switch away
from the tab and back to see another writer's change appear. Open "A long
plan" and read it by range.

### By hand, against the real service

The gateway is configured the same way, with `url` naming the service's
operations and the credential the service gives the gateway. Use a test
item: these are real writes, seen by today's app at once.

Today's service cannot yet be reached this way, and this is the gap to close
before the Work tab is used for real:

- Of the six operations, today's app serves four over HTTP to internal
  callers (its internal routes for reading and updating an item, and for
  finding and reading artifacts), and those also ask for the client ID of a
  live session of today's app, which the gateway has none of. List and search, and edit, are served to its agents in-process only.
- Its artifact read returns the whole document; the ranged read is the one
  section 3.6 asks of the artifact tool (slice 16).

So a run against the real service needs the six operations served at one
path for the gateway's credential: in the service's own process (slice 29),
or before that by a small route in today's app over its existing stores.
Until one exists, run against the stub.
