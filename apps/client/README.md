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

## The phone app (iOS, Capacitor)

The same client, in Capacitor's native shell (`docs/app.md` section 4.10,
decision 3; the owner chose Capacitor so phone and web come from this one
codebase, as in today's app). `ios/` is the Xcode project; `capacitor.config.ts`
configures it. It is installed beside today's app under its own bundle ID, so
no notification crosses between them.

| What | Where |
|---|---|
| The client | Loaded from the gateway (`server.url`), so the phone always runs what the gateway serves. `dist/` is only Capacitor's fallback |
| Push registration | `src/native/push.ts`, through the native bridge: the shell registers with APNs, and the token goes to `POST /api/push/device` once for each login (when the token arrives, and on each sign-in) |
| A tapped notification | Opens its `path`, a route on the gateway's own origin; anything else is refused (`src/native/route.ts`, tested) |
| Withdrawal | `ios/App/App/AppDelegate.swift`: a background push `{"withdraw": key}` removes the shown notification for that key. **Best effort**: iOS may delay or drop background pushes and sends none to a force-quit app; the Needs-you list is always current |
| The web | The web bridge has no push; nothing is asked for |

### The native bridge: the wrapper is swappable

The client never imports a wrapper's packages. It talks to one small
interface, `NativeBridge` (`src/native/bridge.ts`): the platform, the app's
version, and push (permission, registration, the token, a tapped
notification). Planned next, each added to the interface first with a web
fallback: secure storage, haptics, share.

| Adapter | Where | Chosen when |
|---|---|---|
| Web | `src/native/web.ts` | No shell: everything absent or a no-op |
| Capacitor | `src/native/capacitor.ts` | Inside the Capacitor app. **The only file that imports `@capacitor/*`** |

`src/native/index.ts` picks one at startup. `src/native/bridge-imports.test.ts`
fails the build if any other file imports a wrapper's packages (`@capacitor/*`,
`@tauri-apps/*`). Another shell, Tauri for example, is one new adapter in
`src/native/` and its line in `index.ts`, plus its native project.

The app holds no credential: the login is the client's `HttpOnly` cookie, and
a notification carries the item's kind and its chat's name, no content.
Signing out ends the device's push at the gateway.

**Content security policy.** The gateway's policy (`apps/gateway`,
`client_files`) is unchanged. Capacitor's bridge is injected by the native
shell as a WebKit user script, which the page's policy does not govern, and it
talks to native code through WebKit's message handlers, not over the network,
so `script-src 'self'` and `connect-src 'self'` stand. This is to be confirmed
on the device: if the bridge were blocked, `Capacitor.isNativePlatform()`
would be false in the app and it would never ask for notifications.

CI builds the client, not the iOS project.

### Installing it (the owner's steps)

It needs the installation (#110, `docs/install.md`: the gateway at
`https://<mac>.<tailnet>.ts.net:8643` with its CA trusted on the phone) and the
gateway's push (#119, after #112: the `push` section, `/api/push/device`,
`mitzo-gateway push-test`). The signing key is handled by you alone: no agent
reads it.

1. **App ID.** Apple developer site, Identifiers > +: an App ID for the app
   (for example `dev.mitzo.core`; not today's app's), with **Push
   Notifications** on.
2. **Signing key.** Keys > +, with **Apple Push Notifications service** on;
   download `AuthKey_<KEYID>.p8` (offered once). An APNs key you already have
   for today's app works too: one key serves every app of the team. Note the
   Key ID and the Team ID.
3. **Give it to the gateway**, readable by you only:

   ```
   install -m 600 ~/Downloads/AuthKey_<KEYID>.p8 ~/.mitzo-app/secrets/apns.p8
   ```

   add to `~/.mitzo-app/gateway/gateway.json`:

   ```json
   "push": {"apns": {
     "key_file": "/Users/<you>/.mitzo-app/secrets/apns.p8",
     "key_id": "<KEYID>", "team_id": "<TEAMID>",
     "topic": "dev.mitzo.core", "environment": "development"
   }}
   ```

   and restart the gateway (`scripts/app-install/app-install.sh restart gateway`).
4. **Build.** In `apps/client`, with Xcode installed:

   ```
   npm ci
   npm run build
   export MITZO_GATEWAY_URL=https://<mac>.<tailnet>.ts.net:8643
   export MITZO_BUNDLE_ID=dev.mitzo.core      # your App ID, if not this
   npx cap sync ios
   npx cap open ios
   ```

   Every `npx cap` command needs `MITZO_GATEWAY_URL`: without it, or with
   anything but an `https://` origin, the command stops and says why rather
   than building an app that cannot reach the gateway. `MITZO_BUNDLE_ID` is
   optional (default `dev.mitzo.core`); the Xcode project's own identifier is
   the one that signs, so set it too. In Xcode, target **App** > Signing &
   Capabilities: choose your team, and set the bundle identifier to your App
   ID (it must equal `topic` above).
   Connect the phone, choose it, and Run. A build run from Xcode uses APNs's
   development environment, hence `"environment": "development"`.
5. **On the phone.** Allow notifications when asked, and sign in.
6. **Check it.**

   ```
   ~/.mitzo-app/bin/mitzo-gateway push-test --config ~/.mitzo-app/gateway/gateway.json
   ```

   prints `devices 1: accepted 1, unregistered 0, failed 0`, and the phone
   shows **Push test**, from **Mitzo**. `devices 0`: the app has not
   registered; open it and sign in. `failed 1`: the diagnostic names APNs's
   reason and what to check (`BadDeviceToken`: `environment`;
   `DeviceTokenNotForTopic`: `topic`).

The Xcode changes of step 4 (team, bundle ID) stay on your machine; do not
commit them. `npx cap sync ios` writes `ios/App/App/capacitor.config.json`
with your gateway's URL, which is git-ignored.
