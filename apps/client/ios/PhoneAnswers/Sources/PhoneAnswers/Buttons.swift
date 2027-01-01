import Foundation

/// The notification category of a waiting approval, as the gateway sends it.
/// Only Review is registered for it with iOS; the app's own view adds the
/// answers.
public let approvalCategory = "approval"

public let reviewButton = "review"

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
        let parts = identifier.split(separator: ":", maxSplits: 1).map { String($0) }
        guard parts.count == 2, let choice = Choice(rawValue: parts[0]) else {
            self = .other
            return
        }
        self = request.map { answerButton(choice, for: $0) } == identifier
            ? .answer(choice) : .answerToAnother(choice)
    }
}
