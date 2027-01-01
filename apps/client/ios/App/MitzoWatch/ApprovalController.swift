import PhoneAnswers
import SwiftUI
import UserNotifications
import WatchKit
import os

private let log = Logger(subsystem: "dev.mitzo.core", category: "watch")

/// The app's own view of an opened approval, by the rules of the iPhone's:
/// Reject is there if the notification names a request, and Approve once the
/// view holds all of it and the end has been on the screen. Both are buttons
/// of the notification, so iOS gives the answer to the app on the iPhone.
final class ApprovalController: WKUserNotificationHostingController<ApprovalView> {
    private let model = ApprovalModel()

    /// For scrolling, Next and Back.
    override class var isInteractive: Bool { true }

    override var body: ApprovalView { ApprovalView(model: model) }

    override func didReceive(_ notification: UNNotification) {
        // Also takes away Review, which the iPhone app registered: here it
        // could only open this small app.
        model.offer = { [weak self] in self?.notificationActions = $0 }
        model.show(notification.request)
    }

    override func willActivate() {
        super.willActivate()
        // The clock below may have stood still while the wrist was down.
        model.renew()
    }
}

@MainActor
final class ApprovalModel: ObservableObject {
    enum State {
        case getting
        case words(String)
        case request(ApprovalRequest, changed: Bool)
    }

    @Published private(set) var state = State.getting
    @Published private(set) var reading = Reading()
    var offer: ([UNNotificationAction]) -> Void = { _ in }

    /// What an answer is to.
    private var carried: Carried?
    private var identifier: String?
    private var work: Task<Void, Never>?
    private var clock: Task<Void, Never>?

    func show(_ request: UNNotificationRequest) {
        // Another one that arrives while this view is open: whose button is
        // pressed would not be known.
        guard identifier == nil || identifier == request.identifier else {
            return say("Another request has arrived. Close this, and open the one you want to answer.")
        }
        identifier = request.identifier
        work?.cancel()
        let userInfo = request.content.userInfo
        let named = Carried(userInfo: userInfo)
        set(.getting, named)
        work = Task { [weak self] in
            let found = await watchRequest(of: userInfo) { await Phone.shared.ask($0) }
            guard !Task.isCancelled, let self else { return }
            switch found {
            case .success(let (carried, whole)):
                self.set(.request(whole, changed: carried.changed), carried)
            case .failure(let why):
                log.error("no request: \(why.rawValue, privacy: .public)")
                self.say(why.watchWords, why == .notWaiting ? nil : named)
            }
        }
    }

    func look(at box: TextBox) {
        if reading.look(at: box) { offerAnswers() }
    }

    /// Makes the buttons again, with the time as it is now.
    func renew() {
        if carried != nil { offerAnswers() }
    }

    /// Words in place of the request, so no Approve. Reject stays if it is
    /// still known what it would be to.
    private func say(_ words: String, _ named: Carried? = nil) {
        work?.cancel()
        set(.words(words), named)
    }

    private func set(_ state: State, _ carried: Carried?) {
        self.state = state
        self.carried = carried
        reading = Reading()
        if case .request = state { reading.hold() }
        offerAnswers()
        clock?.cancel()
        clock = carried == nil ? nil : Task { [weak self] in
            while (try? await Task.sleep(for: .seconds(buttonAge))) != nil, let self { self.renew() }
        }
    }

    private func offerAnswers() {
        let now = Date()
        offer(carried.map { c in
            reading.answers.map { choice in
                UNNotificationAction(
                    identifier: answerButton(choice, for: c, at: now),
                    title: choice == .approve ? "Approve" : "Reject",
                    options: choice == .approve ? [.authenticationRequired] : [.authenticationRequired, .destructive])
            }
        } ?? [])
    }
}
