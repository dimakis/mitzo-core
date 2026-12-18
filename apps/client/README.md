# mitzo-client

The application's client: today's Mitzo web frontend (React 19, Vite,
TypeScript, Zustand), ported into this repository on a new data layer over the
gateway (`apps/gateway`). The gateway serves the built client from its own
origin (`client_dir` in its configuration).

It has the app shell, the sign-in screen, and the chat screens on a phone:
the chat list, a chat (its transcript, writing and steering, Stop, and
approvals), and opening a chat (the sheet, the account and model picker, and
a working copy of its own).

## Layout

| Path | What |
|---|---|
| `src/data/` | The data layer. No components. `gateway.ts` (plain requests), `events.ts` (the kernel's events by cursor), `refusals.ts` (display text), `store.ts` (sign-in state) |
| `src/data/chat/` | The chat controller. `model.ts` folds the kernel's events into each session's view and transcript, `store.ts` follows the event stream and sends the owner's commands, `describe.ts` gives the words for states and reasons |
| `src/data/open/` | Opening a chat. `picker.ts` turns the kernel's admitted manifests and enrolled accounts into the picker's choices, each unusable account with its reason; `store.ts` reads them, asks the gateway for a working copy, makes the `session.open`, and says which capabilities a chat's harness lacks |
| `src/components/`, `src/pages/` | Screens. They read the stores and call their actions; they never call the gateway or open a stream themselves |
| `src/styles/` | `tokens.css` (the design system, unchanged), `base.css` (the shell and sign-in), and one sheet per chat screen plus `chat-shared.css`, each loaded with its screen |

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
