import PhoneAnswers
import WatchConnectivity
import os

private let log = Logger(subsystem: "dev.mitzo.core", category: "phone")

/// Asks the app on the iPhone, which iOS starts for it if need be.
final class Phone: NSObject, WCSessionDelegate, @unchecked Sendable {
    static let shared = Phone()

    private let lock = NSLock()
    private var ready = false
    private var waiting: [@Sendable () -> Void] = []

    private override init() {
        super.init()
        WCSession.default.delegate = self
        WCSession.default.activate()
    }

    /// Nil if the iPhone did not answer.
    func ask(_ ask: RelayAsk) async -> RelayReply? {
        // The iPhone may fetch the whole request first.
        await bounded(seconds: 25, late: nil) { () -> RelayReply? in
            await withCheckedContinuation { (done: CheckedContinuation<RelayReply?, Never>) in
                self.whenReady {
                    WCSession.default.sendMessage(ask.message) { done.resume(returning: RelayReply(message: $0)) }
                    errorHandler: {
                        log.error("the iPhone did not answer: \($0.localizedDescription, privacy: .public)")
                        done.resume(returning: nil)
                    }
                }
            }
        }
    }

    private func whenReady(_ send: @escaping @Sendable () -> Void) {
        let now = lock.withLock { () -> Bool in
            if !ready { waiting.append(send) }
            return ready
        }
        if now { send() }
    }

    func session(_ session: WCSession, activationDidCompleteWith state: WCSessionActivationState, error: Error?) {
        if let error { log.error("no link to the iPhone: \(error.localizedDescription, privacy: .public)") }
        // Also after an error: then sending says so, and nobody waits.
        let all = lock.withLock { () -> [@Sendable () -> Void] in
            ready = true
            defer { waiting = [] }
            return waiting
        }
        for send in all { send() }
    }
}
