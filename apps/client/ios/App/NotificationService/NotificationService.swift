import PhoneAnswers
import UserNotifications
import os

private let log = Logger(subsystem: "dev.mitzo.core", category: "fetch")

/// iOS runs this before it shows the notification of a waiting approval. The
/// push has no content, so this fetches the request from the gateway, with
/// the secret that can only read, and puts it in the notification.
final class NotificationService: UNNotificationServiceExtension {
    private let lock = NSLock()
    private var deliver: ((UNNotificationContent) -> Void)?
    private var content: UNMutableNotificationContent?
    private var work: Task<Void, Never>?

    override func didReceive(
        _ request: UNNotificationRequest, withContentHandler deliver: @escaping (UNNotificationContent) -> Void
    ) {
        guard let item = request.content.userInfo["key"] as? String,
              let content = request.content.mutableCopy() as? UNMutableNotificationContent else {
            log.error("a push without its key")
            return deliver(request.content)
        }
        lock.withLock {
            self.deliver = deliver
            self.content = content
            work = Task {
                // iOS gives about 30 seconds.
                // Here too, because the Watch cannot ask for this setting.
                let settings = await UNUserNotificationCenter.current().notificationSettings()
                guard settings.showPreviewsSetting != .never else { return finish(.failure(.previewsOff)) }
                finish(await bounded(seconds: 25, late: .failure(.unreachable)) {
                    await fetchRequest(item: item, store: KeychainStore(), transport: URLSessionTransport())
                })
            }
        }
    }

    override func serviceExtensionTimeWillExpire() {
        finish(.failure(.unreachable))
        lock.withLock { work }?.cancel()
    }

    /// Delivers the notification, once.
    private func finish(_ fetched: Result<ApprovalRequest, NoRequest>) {
        let (deliver, content) = lock.withLock { () -> (((UNNotificationContent) -> Void)?, UNMutableNotificationContent?) in
            defer { (self.deliver, self.content) = (nil, nil) }
            return (self.deliver, self.content)
        }
        guard let deliver, let content else { return }
        if case .failure(let why) = fetched { log.error("no request: \(why.rawValue, privacy: .public)") }
        content.show(fetched)
        deliver(content)
    }
}
