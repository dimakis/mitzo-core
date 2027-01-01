import Capacitor
import PhoneAnswers
import UIKit
import UserNotifications
import os

private let log = Logger(subsystem: "dev.mitzo.core", category: "answers")

/// The identifier of a notification that this app itself puts up.
private let own = "mitzo-phone-"

/// An answer on its way.
@MainActor private final class Answering {
    /// What can be said of it so far.
    var known: AnswerResult
    var timeIsUp = false
    var background = UIBackgroundTaskIdentifier.invalid

    init(_ known: AnswerResult) { self.known = known }
}

/// The app's notification delegate. It sends an answer given on a
/// notification, in the background and with no web view, and hands everything
/// else to Capacitor, whose push plugin tells the client.
final class NotificationAnswers: NSObject, UNUserNotificationCenterDelegate {
    private let center = UNUserNotificationCenter.current()
    private let relay: PhoneRelay
    private let lock = NSLock()
    private var router: NotificationRouter?
    /// Taps that came before Capacitor was there, on a cold start.
    private var early: [UNNotificationResponse] = []

    init(relay: PhoneRelay) { self.relay = relay }

    /// At launch, before iOS hands over the tap that launched the app.
    func start() { center.delegate = self }

    func register(watchApp: Bool) {
        let review = UNNotificationAction(identifier: reviewButton, title: "Review", options: [.foreground])
        let reject = UNNotificationAction(
            identifier: rejectButton, title: "Reject", options: [.authenticationRequired, .destructive])
        center.setNotificationCategories(Set(registeredButtons(watchApp: watchApp).map { category, buttons in
            UNNotificationCategory(
                identifier: category, actions: buttons.map { $0 == rejectButton ? reject : review },
                intentIdentifiers: [],
                hiddenPreviewsBodyPlaceholder: "Approval waiting", options: [])
        }))
    }

    /// Capacitor makes itself the delegate when its bridge is made. This
    /// takes that back and passes on what is Capacitor's.
    func attach(_ router: NotificationRouter) {
        let responses = lock.withLock { () -> [UNNotificationResponse] in
            self.router = router
            defer { early = [] }
            return early
        }
        center.delegate = self
        for r in responses { pass(r, to: router, done: {}) }
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification,
        withCompletionHandler done: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        guard let router = lock.withLock({ self.router }) else { return done([.banner, .list, .sound]) }
        if notification.request.identifier.hasPrefix(own) {
            // Capacitor knows only notifications that were pushed.
            done(router.pushNotificationHandler?.willPresent(notification: notification) ?? [.banner, .list])
        } else {
            router.userNotificationCenter(center, willPresent: notification, withCompletionHandler: done)
        }
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
        withCompletionHandler done: @escaping () -> Void
    ) {
        let request = response.notification.request
        let carried = Carried(userInfo: request.content.userInfo)
        let now = Date()
        switch Press(response.actionIdentifier, on: carried) {
        case .answer(let choice), .answerToAnother(let choice), .late(let choice):
            Task { @MainActor in
                // From the Watch, for a notification that came without its
                // request: what the Watch showed is what this app gave it.
                var shown = carried
                if shown == nil, let item = request.content.userInfo["key"] as? String {
                    shown = await relay.given(for: item)
                }
                let press = Press(response.actionIdentifier, on: shown, now: now)
                await answer(choice, press, to: request, shown, done: done)
            }
        case .other:
            let router = lock.withLock { () -> NotificationRouter? in
                if self.router == nil { early.append(response) }
                return self.router
            }
            if let router { pass(response, to: router, done: done) } else { done() }
        }
    }

    private func pass(_ r: UNNotificationResponse, to router: NotificationRouter, done: @escaping () -> Void) {
        if r.notification.request.identifier.hasPrefix(own) {
            router.pushNotificationHandler?.didReceive(response: r)
            done()
        } else {
            router.userNotificationCenter(center, didReceive: r, withCompletionHandler: done)
        }
    }

    /// Sends the answer and says what became of it. Nothing is sent for a late
    /// one, or when the view had shown another request than this
    /// notification's: then this one is shown again. Ends by itself within
    /// the time iOS gives, and at once when iOS says that the time is up.
    @MainActor private func answer(
        _ choice: Choice, _ press: Press, to request: UNNotificationRequest, _ carried: Carried?,
        done: @escaping () -> Void
    ) async {
        let state = Answering(press == .answer(choice) ? .unknown : press == .late(choice) ? .late : .unmatched)
        let work = Task { () -> Void in
            let store = KeychainStore()
            let transport = URLSessionTransport()
            if press == .answer(choice), let carried {
                // iOS gives about 30 seconds. An answer may take the gateway
                // more than ten, and after this it is not known.
                state.known = await bounded(seconds: 24, late: .unknown) {
                    await sendAnswer(choice, to: carried.request, store: store, transport: transport)
                }
            }
            log.info("answer \(choice.rawValue, privacy: .public): \(state.known.rawValue, privacy: .public)")
            if let why = state.known.again,
               await showAgain(request, why, store: store, transport: transport) { return }
            if !state.timeIsUp { await replace(request, with: state.known.notice(for: choice)) }
        }
        let finish = { @MainActor in
            done()
            if state.background != .invalid { UIApplication.shared.endBackgroundTask(state.background) }
        }
        // iOS keeps the app running for this. When the time is up it kills an
        // app that does not end this in a moment, so nothing waits for the
        // work then: what is known is said at once.
        state.background = UIApplication.shared.beginBackgroundTask(withName: "Answer an approval") {
            state.timeIsUp = true
            work.cancel()
            Task { @MainActor in
                await self.replace(request, with: state.known.notice(for: choice))
                finish()
            }
        }
        await work.value
        if !state.timeIsUp { finish() }
    }

    /// Shows the request as it is now, in place of the one that was answered.
    private func showAgain(
        _ old: UNNotificationRequest, _ why: Again, store: KeychainStore, transport: URLSessionTransport
    ) async -> Bool {
        guard let item = old.content.userInfo["key"] as? String else { return false }
        let fetched = await bounded(seconds: 12, late: .failure(.unreachable)) {
            await fetchRequest(item: item, store: store, transport: transport)
        }
        guard case .success = fetched else { return false }
        let content = UNMutableNotificationContent()
        content.categoryIdentifier = approvalCategory
        content.userInfo = old.content.userInfo.filter { ["key", "path"].contains($0.key as? String) }
        content.show(fetched, again: why)
        await put(content, for: old)
        return true
    }

    private func replace(_ old: UNNotificationRequest, with notice: Notice?) async {
        guard let notice else {
            center.removeDeliveredNotifications(withIdentifiers: [old.identifier])
            return
        }
        let content = UNMutableNotificationContent()
        content.title = notice.title
        content.subtitle = old.content.subtitle
        content.body = notice.body
        // No `key`: when the gateway withdraws the approval, this stays.
        content.userInfo = old.content.userInfo.filter { $0.key as? String == "path" }
        await put(content, for: old)
    }

    private func put(_ content: UNMutableNotificationContent, for old: UNNotificationRequest) async {
        content.sound = .default
        content.threadIdentifier = old.content.threadIdentifier
        let name = old.identifier.hasPrefix(own) ? old.identifier : own + old.identifier
        do {
            try await center.add(UNNotificationRequest(identifier: name, content: content, trigger: nil))
        } catch {
            // The old one stays: without it nothing would say that it waits.
            log.error("notice not shown: \(error.localizedDescription, privacy: .public)")
            return
        }
        if name != old.identifier { center.removeDeliveredNotifications(withIdentifiers: [old.identifier]) }
    }
}
