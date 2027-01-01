import Foundation

/// The notification category of a waiting approval, as the gateway sends it.
/// Only Review is registered for it with iOS: while nothing is fetched, there
/// is no approval to name in an answer.
public let approvalCategory = "approval"

/// The category once the request is in the notification.
public let requestCategory = "approval-request"

public let reviewButton = "review"

/// The Reject that is registered. It is for the notification it came with.
public let rejectButton = Choice.reject.rawValue

/// The buttons that are registered with iOS for each category. They serve the
/// Watch too, and a notification whose view did not load. So never Approve:
/// only the app's own view adds it, for it needs the whole request shown, and
/// a rejection lets nothing run. Once the Watch app is installed, its view is
/// the one place to answer on the Watch, and the views alone add Reject.
public func registeredButtons(watchApp: Bool) -> [String: [String]] {
    [approvalCategory: [reviewButton], requestCategory: watchApp ? [reviewButton] : [rejectButton, reviewButton]]
}

/// How long after its button was last made an answer from the Watch counts,
/// in seconds. The Watch could hold an answer while the iPhone is out of
/// reach, and no answer is to count that arrives long after the tap.
public let answerLimit: TimeInterval = 30

/// How often the Watch makes its buttons again. iOS does not say when one was
/// tapped, so each carries the time it was made: the tap came at most this
/// much later.
public let buttonAge: TimeInterval = 10

/// The identifier of an answer's button: the answer, and which request the
/// view showed when it offered it. One view can be handed a second
/// notification while it is open, and iOS does not say which of the two a
/// button is then for. The Watch adds the time, `at`.
public func answerButton(_ choice: Choice, for request: Carried, at: Date? = nil) -> String {
    choice.rawValue + ":" + sha256Hex(request.request)
        + (at.map { ":" + String(Int64($0.timeIntervalSince1970 * 1000)) } ?? "")
}

/// What a pressed button asks of the notification it came with.
public enum Press: Equatable, Sendable {
    case answer(Choice)
    /// An answer to another request than this notification's: not to be sent.
    case answerToAnother(Choice)
    /// An answer from the Watch that took too long to arrive: not to be sent.
    case late(Choice)
    /// Review, a tap or a dismissal.
    case other

    public init(_ identifier: String, on request: Carried?, now: Date = Date()) {
        if identifier == rejectButton {
            self = request == nil ? .answerToAnother(.reject) : .answer(.reject)
            return
        }
        let parts = identifier.split(separator: ":", maxSplits: 2, omittingEmptySubsequences: false).map { String($0) }
        guard parts.count >= 2, !parts[1].isEmpty, let choice = Choice(rawValue: parts[0]) else {
            self = .other
            return
        }
        guard let request, answerButton(choice, for: request) == parts[0] + ":" + parts[1] else {
            self = .answerToAnother(choice)
            return
        }
        guard parts.count == 3 else {
            self = .answer(choice)
            return
        }
        let age = Int64(parts[2]).map { now.timeIntervalSince1970 - Double($0) / 1000 }
        // The two clocks can differ a little; a time that is not one is late.
        self = age.map { $0 <= answerLimit && $0 >= -5 } == true ? .answer(choice) : .late(choice)
    }
}
