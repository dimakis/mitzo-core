# The phone shell (iOS)

A thin native app around the web client the gateway serves
(`docs/app.md` section 4.10, decision 3): the client in a `WKWebView`, plus
what a web page cannot do on a phone. It is installed beside today's app,
under its own bundle ID, so no notification crosses between them.

| What | How |
|---|---|
| Notifications | Registers for push and posts the device token to the gateway (`POST /api/push/device`) as the signed-in page, once per login: when the login cookie appears, at each page load, when the app comes to the front and every 15 seconds while it is in front. The gateway sends through APNs (`apps/gateway`, the `apns` module) |
| Withdrawal | A background push `{"withdraw": key}` removes the shown notification for that key. **Best effort:** iOS may delay or drop background pushes, and delivers none to an app the owner has force-quit, so an answered item's notification can stay on the lock screen; the Needs-you list in the app is always current |
| Tap | Opens the notification's `path`, a route of the client on the gateway's own origin (scheme, host and port); anything else is refused (`Sources/Route.swift`, tested by `Tests/RouteTests.swift`) |
| Links to other sites | A page navigation off the gateway's origin opens in Safari |

It holds no credential: the login is the client's `HttpOnly` cookie, and a
notification carries the item's kind and its chat's name, no content.
Signing out in the client ends the device's push at the gateway.

The Xcode project is generated with [XcodeGen](https://github.com/yonaskolb/XcodeGen)
from `project.yml`. The owner's settings (team, bundle ID, gateway URL, APNs
environment) are in `Local.xcconfig`, made from `Local.xcconfig.example` and
never committed.

Not yet: biometric unlock, and an app icon of its own.

## Checking it without Xcode's GUI

CI does not build iOS. On a Mac with Xcode, from this directory, the app
compiles and links for the simulator, and the route tests run on the Mac:

```
swiftc -sdk "$(xcrun --sdk iphonesimulator --show-sdk-path)" \
  -target arm64-apple-ios17.0-simulator -swift-version 5 -parse-as-library \
  -emit-executable -o /tmp/MitzoCore Sources/Shell.swift Sources/Route.swift
swiftc -D ROUTE_TESTS_MAIN Sources/Route.swift Tests/RouteTests.swift \
  -o /tmp/route-tests && /tmp/route-tests        # all 13 passed
```

In Xcode, the `MitzoCoreTests` target runs the same route tests.

## Installing it (the owner's steps)

This depends on pull requests that may not have merged yet; check before
starting:

- **The installation** (#110): `docs/install.md` and
  `scripts/app-install/app-install.sh`, which put the gateway at
  `https://<mac>.<tailnet>.ts.net:8643` with its CA trusted on the phone.
- **The gateway's push** (#119, after #112): the `push` section,
  `/api/push/device` and `mitzo-gateway push-test`. The log line and the
  `push-test` output quoted below are that pull request's.

The signing key is handled by you alone: no agent reads it.

1. **App ID.** In the Apple developer site, Certificates, Identifiers &
   Profiles > Identifiers > +: an App ID for the shell (for example
   `dev.mitzo.core`; it must differ from today's app's), with **Push
   Notifications** on.
2. **Signing key.** Keys > +, with **Apple Push Notifications service**
   on; download `AuthKey_<KEYID>.p8` (Apple offers it once). A key you
   already have for today's app works too: an APNs key serves every app of
   the team. Note the Key ID, and the Team ID (Membership details).
3. **Give it to the gateway**, readable by you only:

   ```
   install -m 600 ~/Downloads/AuthKey_<KEYID>.p8 ~/.mitzo-app/secrets/apns.p8
   ```

   Then add to `~/.mitzo-app/gateway/gateway.json`, beside the other keys:

   ```json
   "push": {"apns": {
     "key_file": "/Users/<you>/.mitzo-app/secrets/apns.p8",
     "key_id": "<KEYID>",
     "team_id": "<TEAMID>",
     "topic": "dev.mitzo.core",
     "environment": "development"
   }}
   ```

   and restart the gateway (`scripts/app-install/app-install.sh restart gateway`).
   Its log, `~/.mitzo-app/gateway/gateway.log`, says
   `mitzo-gateway: push to api.sandbox.push.apple.com for dev.mitzo.core`.
4. **Build the shell.** On the Mac, with Xcode and `brew install xcodegen`:

   ```
   cd apps/shell-ios
   cp Local.xcconfig.example Local.xcconfig     # then fill it in
   xcodegen generate
   open MitzoCore.xcodeproj
   ```

   Connect the phone, choose it as the destination, and Run. A build run
   from Xcode uses APNs's development environment, which is why
   `environment` above is `development`.
5. **On the phone.** Allow notifications when asked, and sign in with the
   gateway's passphrase. The shell registers the phone for push.
6. **Check it.**

   ```
   ~/.mitzo-app/bin/mitzo-gateway push-test --config ~/.mitzo-app/gateway/gateway.json
   ```

   prints `devices 1: accepted 1, unregistered 0, failed 0`, and the phone
   shows **Push test**, from **Mitzo**. `devices 0` means the shell has not
   registered: open it and sign in. `failed 1` prints an `apns_refused`
   diagnostic with APNs's status and reason and what to check:
   `BadDeviceToken` usually means `environment` does not match the build,
   `DeviceTokenNotForTopic` that `topic` is not the shell's App ID. Fix
   `gateway.json`, restart the gateway and run `push-test` again; the
   phone's registration is kept. `unregistered 1` means APNs says the app
   was removed from the phone; the gateway forgets that registration, and
   the shell registers again the next time it is opened and signed in.

To stop push from the phone, sign out in the shell. To remove it, delete
the app and remove the `push` section; the key file goes to the Trash with
the rest of `~/.mitzo-app` on uninstall.
