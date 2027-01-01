import PhoneAnswers
import UIKit
import UserNotifications
import WatchConnectivity
import os

private let log = Logger(subsystem: "dev.mitzo.core", category: "relay")

/// Gives the Watch app the text of a request that it lacks. It gives nothing
/// else, and takes no answer: that comes from iOS, as on the iPhone.
final class WatchRelay: NSObject, WCSessionDelegate {
    let relay = PhoneRelay { item in
        let settings = await UNUserNotificationCenter.current().notificationSettings()
        guard settings.showPreviewsSetting != .never else { return .failure(.previewsOff) }
        return await bounded(seconds: 20, late: .failure(.unreachable)) {
            await fetchRequest(item: item, store: KeychainStore(), transport: URLSessionTransport())
        }
    }

    /// At launch: a message from the Watch can be what launched the app.
    func start() {
        guard WCSession.isSupported() else { return }
        WCSession.default.delegate = self
        WCSession.default.activate()
    }

    func session(
        _ session: WCSession, didReceiveMessage message: [String: Any],
        replyHandler reply: @escaping ([String: Any]) -> Void
    ) {
        guard let ask = RelayAsk(message: message) else {
            log.error("a message this app does not know")
            return reply(RelayReply.none(.unexpected).message)
        }
        Task { @MainActor in
            let background = UIApplication.shared.beginBackgroundTask(withName: "Fetch a request for the Watch")
            let answer = await relay.reply(to: ask)
            if case .none(let why) = answer { log.error("nothing for the Watch: \(why.rawValue, privacy: .public)") }
            reply(answer.message)
            if background != .invalid { UIApplication.shared.endBackgroundTask(background) }
        }
    }

    func session(_ session: WCSession, activationDidCompleteWith state: WCSessionActivationState, error: Error?) {
        if let error { log.error("no link to the Watch: \(error.localizedDescription, privacy: .public)") }
    }

    func sessionDidBecomeInactive(_ session: WCSession) {}

    /// Another Watch was paired.
    func sessionDidDeactivate(_ session: WCSession) { session.activate() }
}
