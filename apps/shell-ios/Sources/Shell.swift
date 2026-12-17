// The phone shell: the web client the gateway serves, in a WKWebView, plus
// the three things a web page cannot do on a phone (docs/app.md 4.10):
//
// 1. Register for push and hand the device token to the gateway, as the
//    signed-in page itself (POST /api/push/device), whenever the login
//    cookie appears or changes.
// 2. Remove a shown notification when the gateway withdraws it (a
//    background push carrying `withdraw: key`).
// 3. Open the item a tapped notification names (`path`, a route of the
//    client) in the web view.
//
// It holds no credential of its own: the login is the web client's cookie,
// and a notification carries no content. Signing out in the client ends
// the device's push at the gateway.

import SwiftUI
import UserNotifications
import WebKit
import os

private let log = Logger(subsystem: "dev.mitzo.core", category: "shell")

/// The gateway's origin, from Info.plist (`MitzoGatewayURL`).
let gatewayURL: URL = {
    guard let s = Bundle.main.object(forInfoDictionaryKey: "MitzoGatewayURL") as? String,
          let url = URL(string: s), url.scheme == "https", url.host != nil
    else {
        fatalError("MitzoGatewayURL must be the gateway's https URL (Local.xcconfig)")
    }
    return url
}()

@main
struct MitzoCoreApp: App {
    @UIApplicationDelegateAdaptor(AppDelegate.self) private var delegate

    var body: some Scene {
        WindowGroup {
            ShellView(shell: delegate.shell)
                .ignoresSafeArea(.container, edges: .bottom)
        }
    }
}

/// The web view, and what the app delegate asks of it.
@MainActor
final class Shell: NSObject, ObservableObject, WKNavigationDelegate, WKHTTPCookieStoreObserver {
    let webView: WKWebView
    private var deviceToken: String?
    private var registeredFor: String?
    private var registering = false
    private var recheck: Timer?

    override init() {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .default()
        webView = WKWebView(frame: .zero, configuration: config)
        super.init()
        webView.navigationDelegate = self
        webView.allowsBackForwardNavigationGestures = true
        config.websiteDataStore.httpCookieStore.add(self)
        webView.load(URLRequest(url: gatewayURL))
        // Sign-in is a request, not a navigation, and the cookie observer is
        // not always told of a cookie a response sets. So the shell also
        // looks again whenever it comes to the front, and every 15 seconds
        // while it is in front; each look reads cookies only, and posts
        // only when the login is one it has not registered with.
        NotificationCenter.default.addObserver(
            forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main
        ) { [weak self] _ in
            Task { @MainActor in
                self?.startRechecking()
                await self?.registerIfSignedIn()
            }
        }
        NotificationCenter.default.addObserver(
            forName: UIApplication.willResignActiveNotification, object: nil, queue: .main
        ) { [weak self] _ in
            Task { @MainActor in self?.stopRechecking() }
        }
    }

    private func startRechecking() {
        recheck?.invalidate()
        recheck = Timer.scheduledTimer(withTimeInterval: 15, repeats: true) { [weak self] _ in
            Task { @MainActor in await self?.registerIfSignedIn() }
        }
    }

    private func stopRechecking() {
        recheck?.invalidate()
        recheck = nil
    }

    /// Opens a client route from a tapped notification.
    func open(path: String) {
        guard let url = clientRoute(path, gateway: gatewayURL) else {
            log.error("notification path refused: not a route of the gateway")
            return
        }
        webView.load(URLRequest(url: url))
    }

    /// The APNs device token, as lowercase hex.
    func setDeviceToken(_ token: String) {
        deviceToken = token
        registeredFor = nil
        Task { await registerIfSignedIn() }
    }

    nonisolated func cookiesDidChange(in cookieStore: WKHTTPCookieStore) {
        Task { @MainActor in await self.registerIfSignedIn() }
    }

    /// Hands the token to the gateway when there is a login cookie it has
    /// not been registered with. The request is the page's own, so it
    /// carries the login cookie and passes the gateway's origin check.
    private func registerIfSignedIn() async {
        // One look at a time: the observer, a page load and the timer can
        // all ask at once during a sign-in.
        guard let token = deviceToken, !registering else { return }
        registering = true
        defer { registering = false }
        let cookies = await webView.configuration.websiteDataStore.httpCookieStore.allCookies()
        guard let login = cookies.first(where: {
            $0.name == "mitzo_login" && $0.domain == gatewayURL.host && !$0.value.isEmpty
        }) else { return }
        let marker = token + "|" + login.value
        guard registeredFor != marker else { return }
        do {
            let status = try await webView.callAsyncJavaScript(
                """
                const r = await fetch('/api/push/device', {
                  method: 'POST',
                  credentials: 'same-origin',
                  headers: {'Content-Type': 'application/json'},
                  body: JSON.stringify({token: token}),
                });
                return r.status;
                """,
                arguments: ["token": token],
                contentWorld: .page
            ) as? Int
            if status == 200 {
                registeredFor = marker
                log.info("push registered with the gateway")
            } else {
                log.error("push registration refused: status \(status ?? -1, privacy: .public)")
            }
        } catch {
            log.error("push registration failed: \(error.localizedDescription, privacy: .public)")
        }
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        Task { await registerIfSignedIn() }
    }

    /// A page navigation off the gateway's origin (scheme, host and port)
    /// opens in Safari, not in the shell. Frames within the page are the
    /// client's content security policy's business.
    func webView(
        _ webView: WKWebView,
        decidePolicyFor action: WKNavigationAction,
        decisionHandler: @escaping (WKNavigationActionPolicy) -> Void
    ) {
        let isPage = action.targetFrame?.isMainFrame ?? true
        guard isPage, let url = action.request.url,
              url.scheme == "https" || url.scheme == "http",
              !sameOrigin(url, gatewayURL)
        else {
            decisionHandler(.allow)
            return
        }
        UIApplication.shared.open(url)
        decisionHandler(.cancel)
    }
}

struct ShellView: UIViewRepresentable {
    let shell: Shell
    func makeUIView(context: Context) -> WKWebView { shell.webView }
    func updateUIView(_ view: WKWebView, context: Context) {}
}

final class AppDelegate: NSObject, UIApplicationDelegate, UNUserNotificationCenterDelegate {
    @MainActor lazy var shell = Shell()

    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        let center = UNUserNotificationCenter.current()
        center.delegate = self
        center.requestAuthorization(options: [.alert, .sound, .badge]) { granted, error in
            if let error {
                log.error("notification permission failed: \(error.localizedDescription, privacy: .public)")
            } else if !granted {
                log.info("notifications not allowed by the owner")
            }
        }
        application.registerForRemoteNotifications()
        return true
    }

    func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data) {
        let hex = token.map { String(format: "%02x", $0) }.joined()
        Task { @MainActor in self.shell.setDeviceToken(hex) }
    }

    func application(_ application: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: Error) {
        log.error("APNs registration failed: \(error.localizedDescription, privacy: .public)")
    }

    /// A withdrawal: remove the shown notification for that key.
    func application(
        _ application: UIApplication,
        didReceiveRemoteNotification userInfo: [AnyHashable: Any],
        fetchCompletionHandler done: @escaping (UIBackgroundFetchResult) -> Void
    ) {
        guard let key = userInfo["withdraw"] as? String else {
            done(.noData)
            return
        }
        let center = UNUserNotificationCenter.current()
        center.getDeliveredNotifications { shown in
            let ids = shown
                .filter { ($0.request.content.userInfo["key"] as? String) == key }
                .map { $0.request.identifier }
            center.removeDeliveredNotifications(withIdentifiers: ids)
            done(ids.isEmpty ? .noData : .newData)
        }
    }

    /// Shown while the app is open, too.
    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler done: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        done([.banner, .list, .sound, .badge])
    }

    /// A tap opens the item.
    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse,
        withCompletionHandler done: @escaping () -> Void
    ) {
        let path = response.notification.request.content.userInfo["path"] as? String
        Task { @MainActor in
            if let path { self.shell.open(path: path) }
            done()
        }
    }
}
