# mitzo-client

The application's client: today's Mitzo web frontend (React 19, Vite,
TypeScript, Zustand), ported into this repository on a new data layer over the
gateway (`apps/gateway`). The gateway serves the built client from its own
origin (`client_dir` in its configuration).

It has the app shell with today's navigation, the sign-in screen, and the chat
screens: the chat list, a chat (its transcript, writing and steering, Stop, and
approvals), and opening a chat (the sheet, the account and model picker, and
a working copy of its own). And Today (the first of what needs the owner, and
the latest chats), the Inbox (all that needs the owner), the Work tab (slice 3,
below), and More, which has the pages without a tab of their own: Pipelines
(docs/mvp.md line 6.1a, below), Accounts and usage, Settings and Devices, and
signing out.

## Layout

| Path | What |
|---|---|
| `src/data/` | The data layer. No components. `gateway.ts` (plain requests), `events.ts` (the kernel's events by cursor), `follower.ts` (following a stream: duplicates, reopening, the login's end), `refusals.ts` (display text), `store.ts` (sign-in state) |
| `src/data/chat/` | The chat controller. `model.ts` folds the kernel's events into each session's view and transcript, `store.ts` follows the event stream and sends the owner's messages and stops, `outbox.ts` holds the gateway's outbox and its changes, `lists.ts` groups the sessions into the chat list and the runs, `describe.ts` gives the words for states and reasons |
| `src/data/open/` | Opening a chat. `picker.ts` turns the kernel's admitted manifests and enrolled accounts into the picker's choices, each unusable account with its reason; `store.ts` reads them, asks the gateway for a working copy, makes the `session.open`, and says which capabilities a chat's harness lacks |
| `src/data/accounts/` | Accounts and usage. `store.ts` reads them; `add-key.ts` sends an API key the owner adds, once and outside the command path, and keeps it nowhere; `tries.ts` reads the gateway's record of keys added from a device; `signal.ts` says that there may be a new account |
| `src/data/work/` | The Work tab's data layer: `types.ts` (the work-item service's interface), `service.ts` (its requests through the gateway), `store.ts` (the one Work controller), `stub.ts` (the service's stub, for tests and by-hand runs) |
| `src/data/rooms/` | The rooms' data layer (below): `entries.ts` (a room's log entries, checked), `room.ts` (the fold: members, objects, verdicts, holds and the budget), `store.ts` (follows an open room and sends the owner's acts), `describe.ts` (the words) |
| `src/components/`, `src/pages/` | Screens. They read the stores and call their actions; they never call the gateway or open a stream themselves |
| `src/components/chat/` | The parts of an open chat, ported from today's chat screen: its header and settings, the messages with their markdown and code blocks, the tool activity (`activity.ts` gathers neighbouring calls, `toolText.ts` words them), the approval card and the composer |
| `src/components/accounts/` | The form that adds an API key, and the notice, over every screen, of a key added on another device |
| `src/components/Page.tsx`, `src/components/MainNav.tsx` | What the screens share: the frame of every page but a chat (a phone's masthead and the heading), and the one navigation, a phone's tab bar and a wide window's rail |
| `src/appearance.ts`, `src/pages/Settings.tsx` | Today's Appearance settings: theme, accent and font, kept on this device and set before the first render |
| `src/components/AppShell.tsx`, `src/components/desktop/` | The frame round the signed-in screens: on a phone the tab bar, and from 768 px today's navigation rail, and the chat list beside a chat. The screen itself is the phone's, over the same controller, with its wide spacing in its own sheet; it stays mounted when the window crosses that width. The panels' code and styles load only in a wide window |
| `preview/` | The clickable preview (below): its made-up gateway and data, and its build. Never part of the app |
| `src/styles/` | `tokens.css` (the design system, unchanged), `base.css` (the shell and sign-in), and one sheet per chat screen plus `chat-shared.css`, each loaded with its screen, and `work.css` with the Work screens |

## How the chats are read

While the device is signed in, the controller reads the sessions once
(`GET /api/sessions`: the kernel's `session_view` with the gateway's `name`,
`name_source`, `last_input_at`, `last_activity_at` and, for a service's
background run, `run`), then follows every session's events after that read's
cursor. Nothing is read from the start of the log for the list.

- An open chat follows its own session's events for its transcript, and
  resumes where it stopped when opened again. A long chat opens at its end
  (docs/app.md section 4.5): the gateway's index gives where each of its
  turns starts (`GET /api/sessions/ID/turns`), and the chat reads its events
  after the start of its last page of turns (`PAGE_TURNS`), on the session's
  read (`GET /api/sessions/ID`). Scrolling up to the top, or "Show earlier
  messages" there, reads the page before, whole turns, on a stream of its own
  that closes at the first event shown, and puts it in front; the last one is
  read from the start of the log and the transcript is then the fold from the
  start. A page the kernel no longer
  keeps says so. A chat with fewer turns, or whose turns or read cannot be
  had, is read from the start (`/api/events?after=start&session=ID`).
- A stream that closes is opened again after the last cursor it folded, so
  nothing is missed or folded twice.
- A list read that fails because the gateway or the kernel was unreachable,
  or the gateway's index is behind (`index_behind`), is tried again after a
  wait. Any other refusal is shown as it is; one that says the login has ended
  signs the device out.

The list re-reads one session (`GET /api/sessions/{id}`) only when an event
cannot settle it alone:

- an operation from before the read changed;
- an approval or unknown outcome may have cleared;
- a session named only by its number got its first input;
- a service wrote in a session not known as a run, and the owner has not
  written in it (once per session).

A read older than an event already folded is ignored, so a chat's state never
goes backwards. A session stays due for a read until one is applied: a stale
or failed read is tried again, and a session still due is read again on its
next event or when the list's stream opens again.

Commands carry the owner and generation from `/api/me` and the identifiers
from the events. A command whose answer was lost is sent again unchanged,
with the same ID, only when the owner asks ("Send again").

## The owner's messages and stops

A message written goes to the gateway's outbox (`POST /api/messages`), not to
the kernel: the gateway holds it until the session can take it, and decides
whether it goes as a turn or a steer. `src/data/chat/outbox.ts` holds the
wire's shapes (a message's state, a stop's hold) and folds the changes:
outbox `events` on the list's stream, and `GET /api/messages` again at every
stream connection, an event newer than the listing winning.

- A message is posted under one device-made ID; a post that fails is posted
  again, with the same ID, when the connection returns — and tried again
  shortly, a bounded number of times, while it stays — so it is stored once.
  A message waiting, kept back by a stop, or refused is shown below the
  transcript with what became of it, and can be taken back into the composer
  (if it was certainly never sent) or sent again. A take-back returns the text
  to the composer however the device learns it happened — the answer, an
  event, or a retry — so a lost answer cannot lose it; a message that
  finishes at the gateway without its take-back settled (taken back and sent
  look alike in a listing) is asked which way it went, for the gateway
  answers an already-taken-back message the same again; while a take-back of
  a not-yet-stored message is unresolved, no post of it goes out, so it
  cannot be both taken back and sent. An expired approval's "Ask again" is
  the owner writing too: it goes through the outbox under an ID made from its
  operation (`ask.<session>.<op>`), so it is stored once, lifts a stop's hold
  and waits its turn behind other waiting messages.
- A steer not delivered goes as the next turn by itself; one discarded, or
  whose delivery is unknown, goes again as a new message only when the owner
  asks, under an ID made from the steer (`again.<session>.<steer>`), the same
  on every device. A resend taken back spends its ID: the next ask goes under
  the next (`...` `.2`, `.3`, ...), until one is unused.
- Stop is a request to the gateway (`POST /api/stop`) that holds the session
  and cancels the running turn (or restarts the instance for "Stop
  everything"). The hold and its commands' answers are shown in words, with
  "Complete the stop", "Stop again" and "Lift the hold" as they apply, and it
  lifts when the owner next writes.
- The header's "Settings" hold what the kernel lets the owner change in an
  open chat. Choosing a mode (Ask, Agent, Auto) sends one `session.set_mode`
  with the policy revision of the mode shown, so a turn that starts or ends
  does not refuse it, and the header shows the kernel's mode, changing on
  its `session.mode_changed` event, not on the tap. "Close chat"
  asks first, because closing discards work; "Close the chat" then sends one
  `session.close` with the session's revision, and the chat shows "Closed"
  from the kernel's `session.closed` event, not from the answer. A closed or
  abandoned chat has no settings; its mode stays in the header.
- What the chat needs from the owner is shown in the chat, above the
  composer: the Needs-you list's own items for that session (an unknown
  outcome with Acknowledge, a recovery hold, a chat that could not be shown
  stopped with Retry and Abandon, and the rest), drawn by the same component
  from the same store. A waiting approval stays the approval card's.

Devices (from More, `/devices`) lists every device's
login, live or expired, with this device marked. Another device is removed
after the owner confirms (its login and notifications end; its agents keep
running), and this device's login is renewed with the passphrase
(`GET /api/devices`, `POST /api/devices/remove`, `POST /api/devices/renew`).

In a wide window the navigation and the chat list beside a chat fold and
resize, and stay as left on this device (`localStorage`). Not here yet, from
today's desktop: the resources panel and the status bar.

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
npm run preview:page   # preview.html, the clickable preview (below)
```

`NOTICE` records the ported code's origin and licence.

## The clickable preview

`npm run preview:page [-- OUT.html]` writes the whole client as one HTML file
that loads nothing, for judging a change by clicking through it. It is the
client's own `main.tsx` and styles over a made-up gateway, in `preview/`. The
bar above it names the commit, opens the page in another example state, and
starts it again. Commands change the made-up state until then: an approved
request runs and leaves the Inbox, and a new chat answers its first message.
No agent runs, and no key is kept.

It opens in Mitzo's preview, which gives a page no network, no storage and no
address of its own, and at most 5 MB. Anything the made-up gateway has no
answer for, any failure and any link out of the client is said under the bar.

To show a new screen or case:

1. Add its data in `preview/data/`: `chats.ts`, `work.ts`, or `states.ts` for
   the rest and for a new example state. The data has the client's own types,
   so a change of those that breaks the preview fails `npm run typecheck`.
   Times are offsets from now, and names are made up.
2. If the screen asks for something new, answer it in `preview/gateway.ts`: a
   request in `routes`, a command in `commands`. What needs the owner is read
   off the chats where it can be (`needsYou`).
3. Add its path to the list in `preview/app.test.tsx`, which opens every page
   and fails on a request without an answer.

`preview/page.test.ts` builds the file and checks its size and that it loads
nothing. Where there is a browser (CI has Chrome; elsewhere name one in
`PREVIEW_BROWSER`) it also opens every tab. `npm run build` fails if the app
would hold any of the preview, a test's fixtures or the work stub
(`preview/guard.ts`).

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
| Answering an approval | In native code, from the notification, without the client: [below](#answering-from-a-notification) |
| The web | The web bridge has no push; nothing is asked for |

### The native bridge: the wrapper is swappable

The client never imports a wrapper's packages. It talks to one small
interface, `NativeBridge` (`src/native/bridge.ts`): the platform, the app's
version, and push (permission, registration, the token, a tapped
notification, and the digests of the two secrets below). Planned next, each added to the interface first with a web
fallback: secure storage, haptics, share.

| Adapter | Where | Chosen when |
|---|---|---|
| Web | `src/native/web.ts` | No shell: everything absent or a no-op |
| Capacitor | `src/native/capacitor.ts` | Inside the Capacitor app. **The only file that imports `@capacitor/*`** |

`src/native/index.ts` picks one at startup. `src/native/bridge-imports.test.ts`
fails the build if any other file imports a wrapper's packages (`@capacitor/*`,
`@tauri-apps/*`). Another shell, Tauri for example, is one new adapter in
`src/native/` and its line in `index.ts`, plus its native project.

The app holds no login: that is the client's `HttpOnly` cookie. It holds two
secrets of its own, for the next section only. A push carries the item's kind
and its chat's name, no content. Signing out ends the device's push and both
secrets at the gateway.

**Content security policy.** The gateway's policy (`apps/gateway`,
`client_files`) is unchanged. Capacitor's bridge is injected by the native
shell as a WebKit user script, which the page's policy does not govern, and it
talks to native code through WebKit's message handlers, not over the network,
so `script-src 'self'` and `connect-src 'self'` stand. This is to be confirmed
on the device: if the bridge were blocked, `Capacitor.isNativePlatform()`
would be false in the app and it would never ask for notifications.

CI builds the client, not the iOS project. It checks that the project is
whole and runs the Swift package's tests (`src/native/ios-project.test.ts`).

### Answering from a notification

An approval is approved or rejected from its notification, without opening the
app (`docs/app.md` section 4.3). The gateway's side is its `phone_answers`
module.

| Part | Where | What it does |
|---|---|---|
| The package | `ios/PhoneAnswers` | The secrets, fetching and checking a request, sending an answer, and every word the phone says about them. No interface and no Capacitor, so `swift test` runs there |
| The service extension | `ios/App/NotificationService` | iOS runs it before the notification is shown. It fetches the request and puts it in the notification |
| The view | `ios/App/NotificationView` | The opened notification. Approve is there once it holds the whole request and the end has been on the screen; Reject needs neither. `RequestText.swift` is the one place that knows whether a long text is scrolled or paged |
| The answer | `ios/App/App/NotificationAnswers.swift` | The app's notification delegate. It sends the answer in the background, within about 25 seconds, and replaces the notification if it did not work |
| The digests | `ios/App/App/PhoneAnswersPlugin.swift` | Gives the client the digests of both secrets, which it registers with the push token |
| The Watch app | `ios/App/MitzoWatch` | Its own view of the notification, by the same rules. It does nothing else |
| The Watch's text | `ios/App/App/WatchRelay.swift` | Gives the Watch app the text of a request that it lacks, in parts |

- **Two secrets, and neither is the login.** The phone makes them, and only
  their SHA-256 leaves it. One can only read a waiting approval: the app and
  both extensions have it, in a shared Keychain group. The other can only
  approve once or reject: it is in the app's own group, which the extensions
  cannot open. Both stay on this device.
- **No Approve unless all of the text is there.** Its length and its SHA-256
  must be the ones the gateway names. Up to 16 KB travels in the
  notification; the view fetches a longer one, and checks that it is the same.
- **A button names the request it was offered for.** iOS can hand one open view
  a second notification, and does not say which one a button is then for.
- **An answer is never kept to be sent later.** The phone says "nothing was
  decided" only when that is certain. A lost reply is asked for once more at
  once, with the same answer, which has one effect at the gateway.
- **The Watch holds no login and no secret.** Its buttons are buttons of the
  notification: iOS gives the answer to the app on the iPhone, which sends it
  as it does its own. The Watch has the request from the notification, or asks
  the iPhone for it, and checks the SHA-256 itself.
- **An answer from the Watch counts for 30 seconds.** The Watch could hold one
  while the iPhone is out of reach. iOS does not say when a button was tapped,
  so the Watch's buttons carry the time they were made, and are made again
  every 10 seconds. The iPhone sends nothing for an older one, and says so.
- **Reject and Review are registered with iOS, and Approve never is.** So where
  the view did not load, and on a Watch, there are those two. Reject needs a
  request to name: the gateway's push has the category `approval`, with Review
  only, and the service extension changes it to `approval-request` once it has
  fetched the request.
- **Once the Watch app is installed, Review alone is registered**, so that its
  view is the one place to answer on the Watch. The views, there and on the
  iPhone, add Reject themselves. The app on the iPhone sees to this when it
  runs, which the Watch app's first message to it also causes.
- **Not tried on a device yet:** that the Watch uses this view for a
  notification the iPhone sends on, that the text arrives there, what the
  unlock rule does for an answer from the Watch, and that its buttons can be
  made again while they are on the screen.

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
3. **Give it to the gateway**, where the gateway can always read it: it runs
   as a LaunchAgent, so it must not depend on macOS privacy access to
   `~/Downloads`, and neither should a file you might clean out later. Put
   the key in the installation's secrets (yours alone), then run the push
   step on that path (`docs/install.md`, "Push notifications"):

   ```
   install -m 600 ~/Downloads/AuthKey_<KEYID>.p8 ~/.mitzo-app/secrets/apns.p8
   scripts/app-install/app-install.sh push ~/.mitzo-app/secrets/apns.p8 \
     --team-id <TEAMID> --key-id <KEYID>
   ```

   The push step adds the `push` section to the existing `gateway.json`
   (only the key's path is recorded) and prints the restart:
   `scripts/app-install/app-install.sh restart gateway`. `--topic` defaults
   to `dev.mitzo.core` (your App ID).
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
   optional (default `dev.mitzo.core`).

   Your team goes in a file that git ignores, once:

   ```
   cp ios/local.xcconfig.example ios/local.xcconfig     # then put your Team ID in it
   ```

   It serves the app, its two extensions and the Watch app, and the App ID can be set there
   too (it must equal `topic` above). Xcode registers the others' own IDs
   by itself. In Xcode, connect the phone, choose it, and Run. A build run
   from Xcode uses APNs's development environment, hence step 3's default
   `--environment development` (`production` for TestFlight or the App Store).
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

7. **Answer from a notification.** In the phone's Settings, Notifications,
   Mitzo Core, Show Previews must not be Never. **With Always, a request can be
   read on the locked phone**; with When Unlocked, only after Face ID. Then, with
   the phone locked:

   | Ask an agent for | Open the notification, and |
   |---|---|
   | A short command | Approve. Face ID comes first, then the command runs |
   | Another one | Reject. The agent is told |
   | A long command | Approve is missing until you have scrolled to the end |
   | A file, in Ask mode | Approve, and look at the file |
   | Anything, then flight mode | Approve. It says that nothing was decided |

8. **Check the keyboard.** Open a chat with more than a screen of messages and
   tap the message field. The chat's title and the buttons beside it stay at
   the top, also while you drag the messages. Close the keyboard: no gap is
   left at the bottom.

9. **Answer from the Watch** (watchOS 11 or later). In the Watch app on the
   phone, install Mitzo Core if it is not on the Watch yet, and open the app on
   the phone once. Then lock the phone, and with the Watch on your wrist:

   | Ask an agent for | Open the notification on the Watch, and |
   |---|---|
   | A short command | Approve. The command runs, and the phone stays locked |
   | Another one | Reject. The agent is told |
   | A long command | Approve is missing until you have gone to the end, by scrolling or with Next |
   | A file, in Ask mode | Approve, and look at the file |

If you set the team or the bundle ID in Xcode before there was a
`local.xcconfig`, undo that first: `git checkout ios/App/App.xcodeproj`.
`npx cap sync ios` writes `ios/App/App/capacitor.config.json`
with your gateway's URL, which is git-ignored.

## Pipelines

`src/pages/Pipelines.tsx` lists the background runs of services: the sessions
the gateway marks `run` (the rule is in `apps/gateway/src/chats.rs`). Every
session is in this list or in the chat list, never in both. A row has the
run's state, its last activity, the service and the budget.

A run (`src/pages/Run.tsx`, `/pipelines/ID`) is its transcript with no
composer, its approvals, Stop, and the recovery controls the chat page and
Needs you have. The owner's input, from any device, makes the session a chat:
it moves to Chats, and its run page opens the chat instead.

Stop cancels the turn and sets the gateway's hold, as in a chat. The hold
covers what the gateway sends. A service that submits straight to the kernel,
as the maintenance client does, can start another turn, and the page says so.

A chat opened here is known by its command's ID, a bare UUID
(`src/data/open/store.ts`). Keep that form: the gateway relies on it to never
take a chat for a run.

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

## Rooms

A room is a group chat of the owner and agents (`docs/rooms.md`). **The room
service is not built**, so today this is the data layer alone, tested against
recorded entries (`src/data/rooms/test-fixtures.ts`). The fields of an entry
are a proposal, written in `docs/rooms.md` section 5.6. The routes are one
too, and are all in `src/data/rooms/store.ts`:

| Route | What |
|---|---|
| `GET /api/rooms/ID/entries?after=SEQ` | The room's entries after its cursor, as server-sent `entry` events |
| `POST /api/rooms/ID/posts` | The owner's post: its text, the members it goes to, and the message it links to |
| `POST /api/rooms/ID/taps` | The owner's answer to a hold, named by the hold's entry |
| `POST /api/rooms/ID/stop` | A stop: the members it names, and a restart command for each |
| `POST /api/rooms/ID/budget` | The turn budget |

- **Everything about a room is the fold of its entries.** Members, objects,
  verdicts, what waits, the hold and the budget used are computed, and nothing
  about a room is kept anywhere else. A reconnecting client reads on from its
  cursor.
- **What a member is doing is the kernel's**, from the chat controller that
  already follows every session, with the gateway's record of a stop. Only an
  attempt with no answer comes from the log.
- **Each act carries its own request ID**, so one whose answer was lost is sent
  again unchanged and has one effect.
- The composer's Stop needs no room route: it cancels each member's current
  turn and holds nothing.
- The view has no line limit (`docs/rooms.md` section 8.2). To check one, run
  the tests with `ROOM_VIEW_LINE_BUDGET=1500`, or any other number of lines.
