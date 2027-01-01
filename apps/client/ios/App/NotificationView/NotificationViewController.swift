import PhoneAnswers
import UIKit
import UserNotifications
import UserNotificationsUI
import os

private let log = Logger(subsystem: "dev.mitzo.core", category: "view")

/// The app's own view of an opened approval. Reject is there if the
/// notification names a request, and Approve once the view holds all of it and
/// the end has been on the screen.
final class NotificationViewController: UIViewController, UNNotificationContentExtension {
    private let heading = UILabel()
    private let chat = UILabel()
    private let note = UILabel()
    private let expires = UILabel()
    private let hint = UILabel()
    private let request = RequestText(way: .scroll)
    private let all = UIStackView()

    private var reading = Reading()
    /// What an answer is to.
    private var carried: Carried?
    /// The notification this view is for.
    private var identifier: String?
    private var work: Task<Void, Never>?

    override func viewDidLoad() {
        super.viewDidLoad()
        for (label, style) in [(heading, UIFont.TextStyle.headline), (chat, .subheadline), (note, .subheadline),
                               (expires, .footnote), (hint, .footnote)] {
            label.font = .preferredFont(forTextStyle: style)
            label.adjustsFontForContentSizeCategory = true
            label.numberOfLines = 0
            all.addArrangedSubview(label)
        }
        for label in [chat, expires, hint] { label.textColor = .secondaryLabel }
        hint.text = "Scroll to the end to approve"
        all.insertArrangedSubview(request, at: 3)
        all.axis = .vertical
        all.spacing = 6
        view.addSubview(all)
        all.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            all.topAnchor.constraint(equalTo: view.topAnchor, constant: 12),
            all.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 16),
            all.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -16),
            all.bottomAnchor.constraint(equalTo: view.bottomAnchor, constant: -12),
        ])
        request.moved = { [weak self] in self?.look() }
        offer()
    }

    func didReceive(_ notification: UNNotification) {
        let content = notification.request.content
        // iOS hands over another one that arrives while this view is open,
        // and does not say which of the two a button is then for.
        guard identifier == nil || identifier == notification.request.identifier else {
            return say("Another request has arrived. Close this, and open the one you want to answer.")
        }
        identifier = notification.request.identifier
        work?.cancel()
        reading = Reading()
        let named = Carried(userInfo: content.userInfo)
        carried = named
        heading.text = content.title
        chat.text = content.subtitle.isEmpty ? content.body : content.subtitle
        let long = named.map { $0.text == nil } ?? false
        show(only: long ? "Getting the whole request…" : nil)
        offer()
        work = Task { @MainActor [weak self] in
            let settings = await UNUserNotificationCenter.current().notificationSettings()
            guard !Task.isCancelled, let self else { return }
            guard settings.showPreviewsSetting != .never else {
                return self.say(NoRequest.previewsOff.words, named)
            }
            let found = await Self.request(of: content)
            guard !Task.isCancelled else { return }
            switch found {
            case .success(let (carried, whole)): self.show(whole, carried)
            case .failure(let why):
                log.error("no request: \(why.rawValue, privacy: .public)")
                self.say(why.words, why == .notWaiting ? nil : named)
            }
        }
    }

    /// The whole request: from the notification, or for a long one from the
    /// gateway, and then only if it is still the one that came with it.
    private static func request(
        of content: UNNotificationContent
    ) async -> Result<(Carried, ApprovalRequest), NoRequest> {
        guard let carried = Carried(userInfo: content.userInfo) else {
            return .failure(Shown.problem(in: content.userInfo) ?? .unreachable)
        }
        if let whole = carried.whole { return .success((carried, whole)) }
        guard carried.text == nil, let item = content.userInfo["key"] as? String else { return .failure(.unexpected) }
        let fetched = await bounded(seconds: 25, late: .failure(.unreachable)) {
            await fetchRequest(item: item, store: KeychainStore(), transport: URLSessionTransport())
        }
        return fetched.flatMap { carried.matches($0) ? .success((carried, $0)) : .failure(.changed) }
    }

    private func show(_ whole: ApprovalRequest, _ carried: Carried) {
        self.carried = carried
        reading.hold()
        heading.text = whole.title
        chat.text = whole.chat
        expires.text = expiry(whole.expiresAt)
        request.show(whole.text)
        show(only: carried.changed ? "The request has changed. Nothing was decided. This is the new one." : nil)
        offer()
        view.setNeedsLayout()
    }

    /// Words in place of the request, so no Approve. Reject stays if it is
    /// still known what it would be to.
    private func say(_ words: String, _ named: Carried? = nil) {
        work?.cancel()
        reading = Reading()
        carried = named
        show(only: words)
        offer()
        view.setNeedsLayout()
    }

    private func show(only words: String?) {
        note.text = words
        note.isHidden = words == nil
        for v in [request, expires, hint] { v.isHidden = !reading.hasWhole }
    }

    private func look() {
        if reading.look(at: request.box) { offer() }
    }

    private func offer() {
        // Its place stays, so that nothing moves as Approve appears.
        hint.alpha = reading.endSeen ? 0 : 1
        hint.isAccessibilityElement = !reading.endSeen
        let answers = carried.map { c in
            reading.answers.map { choice in
                UNNotificationAction(
                    identifier: answerButton(choice, for: c),
                    title: choice == .approve ? "Approve" : "Reject",
                    options: choice == .approve ? [.authenticationRequired] : [.authenticationRequired, .destructive])
            }
        }
        let review = UNNotificationAction(identifier: reviewButton, title: "Review", options: [.foreground])
        extensionContext?.notificationActions = (answers ?? []) + [review]
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        guard view.bounds.width > 32 else { return }
        let wanted = all.systemLayoutSizeFitting(
            CGSize(width: view.bounds.width - 32, height: UIView.layoutFittingCompressedSize.height),
            withHorizontalFittingPriority: .required, verticalFittingPriority: .fittingSizeLevel).height + 24
        if abs(preferredContentSize.height - wanted) > 1 {
            preferredContentSize = CGSize(width: view.bounds.width, height: wanted)
        }
        look()
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        look()
    }
}
