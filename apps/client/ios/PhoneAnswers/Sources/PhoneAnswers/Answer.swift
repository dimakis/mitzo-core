import Foundation

public enum Choice: String, CaseIterable, Sendable {
    case approve
    case reject
}

/// What became of an answer: the gateway's own outcomes first, then what the
/// phone can tell by itself.
public enum AnswerResult: String, CaseIterable, Sendable {
    case approved
    case rejected
    case expired
    case answered
    case changed
    case notWaiting = "not_waiting"
    case refused
    case notSent = "not_sent"
    case unknown
    /// The login that the secret belongs to has ended.
    case signIn = "sign_in"
    /// The gateway was never reached.
    case offline
    /// The gateway did not take the answer.
    case notTaken = "not_taken"
    /// It came from the Watch too long after the tap, and was not sent.
    case late
    /// The button named another request than its notification, or none: not
    /// sent.
    case unmatched
    /// This app holds no answering secret that it can use now.
    case notSetUp = "not_set_up"

    /// The gateway's name for an outcome; nil for one this app does not know.
    init?(outcome: String) {
        switch AnswerResult(rawValue: outcome) {
        case nil, .signIn, .offline, .notTaken, .late, .unmatched, .notSetUp: return nil
        case .some(let r): self = r
        }
    }

    /// Set if the request is to be shown again, for another answer.
    public var again: Again? {
        switch self {
        case .changed: return .changed
        case .unmatched: return .unmatched
        default: return nil
        }
    }

    /// The notification that replaces the one that was answered, or nil when
    /// the answer worked and that one only goes away.
    public func notice(for choice: Choice) -> Notice? {
        let not = choice == .approve ? "Not approved" : "Not rejected"
        switch self {
        case .approved, .rejected:
            return nil
        case .expired:
            return Notice("\(not): too late", "The request had expired. Nothing was decided.")
        case .answered:
            return Notice("\(not): already answered",
                          "This request was answered before your tap arrived. Your tap changed nothing.")
        case .changed:
            return Notice("\(not): the request has changed", "Nothing was decided. Open Mitzo to see it.")
        case .notWaiting:
            return Notice("\(not): no longer waiting", "Nothing was decided.")
        case .refused:
            return Notice("Mitzo did not run it", "Your answer arrived, but Mitzo did not run the call.")
        case .notSent:
            return Notice("Nothing was decided", "Mitzo could not take your answer just now. Open it to try again.")
        case .unknown:
            return Notice("Not known if your answer arrived", "No reply came back. Open Mitzo to check.")
        case .signIn:
            return Notice("Nothing was decided", "Sign in to Mitzo again, then answer there.")
        case .offline:
            return Notice("Nothing was decided",
                          "Your phone could not reach Mitzo, so your answer was not sent.")
        case .notTaken:
            return Notice("Nothing was decided", "Mitzo did not take your answer. Open it to answer there.")
        case .late:
            return Notice("\(not): your answer came too late",
                          "It took too long from your Watch, so it was not sent. Nothing was decided.")
        case .unmatched:
            return Notice("Nothing was decided",
                          "Your answer could not be matched to this request. Open Mitzo to answer there.")
        case .notSetUp:
            return Notice("Nothing was decided",
                          "This phone could not send your answer. Open Mitzo to answer there.")
        }
    }
}

/// Why a request is shown again after an answer.
public enum Again: String, Codable, CaseIterable, Sendable {
    case changed
    case unmatched

    public var words: String {
        switch self {
        case .changed: return "The request has changed. Nothing was decided. This is the new one."
        case .unmatched: return "Your answer could not be matched to this request. Nothing was decided. It still waits."
        }
    }
}

public struct Notice: Equatable, Sendable {
    public let title: String
    public let body: String

    init(_ title: String, _ body: String) {
        self.title = title
        self.body = body
    }
}

/// Sends one answer. A lost reply is asked for once more, at once, with the
/// same answer: it has one effect at the gateway however often it arrives.
/// Nothing is kept to be sent later, and cancelling the task ends it.
public func sendAnswer(
    _ choice: Choice, to request: String, store: any SecretStore, transport: any Transport
) async -> AnswerResult {
    guard let secret = try? store.read(.answers),
          let url = URL(string: secret.origin + "/api/phone/answer"),
          let named = (try? JSONSerialization.jsonObject(with: Data(request.utf8))) as? [String: Any],
          let body = try? JSONSerialization.data(
              withJSONObject: ["request": named, "answer": choice.rawValue] as [String: Any])
    else { return .notSetUp }

    var lost = false
    for _ in 0..<2 {
        switch await transport.post(url, bearer: secret.secret, body: body) {
        case .reply(let status, let data):
            return read(status, data, afterLoss: lost)
        case .notSent:
            return lost ? .unknown : .offline
        case .lost:
            lost = true
        }
        if Task.isCancelled { break }
    }
    return .unknown
}

private func read(_ status: Int, _ body: Data, afterLoss: Bool) -> AnswerResult {
    if status == 200 {
        let whole = (try? JSONSerialization.jsonObject(with: body)) as? [String: Any]
        let r = (whole?["outcome"] as? String).flatMap(AnswerResult.init(outcome:)) ?? .unknown
        // That this try did not reach the kernel says nothing of the first.
        return r == .notSent && afterLoss ? .unknown : r
    }
    // So with a refusal. And only the gateway's own, which come before it
    // does anything, are certain: a proxy's error is not.
    guard !afterLoss, let code = refusalCode(body) else { return .unknown }
    switch code {
    case "not_signed_in", "login_expired": return .signIn
    case "bad_request", "forbidden_origin", "store_unavailable": return .notTaken
    default: return .unknown
    }
}
