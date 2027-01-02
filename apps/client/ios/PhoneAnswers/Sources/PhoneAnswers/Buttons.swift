import Foundation

/// The notification category of a waiting approval, as the gateway sends it.
/// Only Review is registered for it with iOS: while nothing is fetched, there
/// is no approval to name in an answer.
public let approvalCategory = "approval"

/// The category once the request is in the notification. Reject and Review are
/// registered for it. Approve never is: only the app's own view adds it, for
/// it needs the whole request shown, and a rejection lets nothing run.
public let requestCategory = "approval-request"

public let reviewButton = "review"

/// The Reject that is registered. It is for the notification it came with.
public let rejectButton = Choice.reject.rawValue

/// The identifier of an answer's button: the answer, and which request the
/// view showed when it offered it. One view can be handed a second
/// notification while it is open, and iOS does not say which of the two a
/// button is then for.
public func answerButton(_ choice: Choice, for request: Carried) -> String {
    choice.rawValue + ":" + sha256Hex(request.request)
}

/// What a pressed button asks of the notification it came with.
public enum Press: Equatable, Sendable {
    case answer(Choice)
    /// An answer to another request than this notification's: not to be sent.
    case answerToAnother(Choice)
    /// Review, a tap or a dismissal.
    case other

    public init(_ identifier: String, on request: Carried?) {
        if identifier == rejectButton {
            self = request == nil ? .answerToAnother(.reject) : .answer(.reject)
            return
        }
        let parts = identifier.split(separator: ":", maxSplits: 1).map { String($0) }
        guard parts.count == 2, let choice = Choice(rawValue: parts[0]) else {
            self = .other
            return
        }
        self = request.map { answerButton(choice, for: $0) } == identifier
            ? .answer(choice) : .answerToAnother(choice)
    }
}
