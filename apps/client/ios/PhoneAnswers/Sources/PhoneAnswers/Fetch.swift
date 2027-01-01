import Foundation

/// A waiting approval whole, as the gateway wrote it. Its text is checked
/// against its digest when one is made: to hold one is to have all of it.
public struct ApprovalRequest: Equatable, Sendable {
    public let title: String
    public let chat: String
    /// Milliseconds since 1970.
    public let expiresAt: Double
    /// The gateway's text. Shown as it is: never changed or shortened.
    public let text: String
    /// `sha256:` and 64 hexadecimal digits.
    public let digest: String
    /// What an answer sends back unchanged: a JSON object.
    public let request: String

    init?(title: String, chat: String, expiresAt: Double, text: String, digest: String, request: String) {
        guard !text.isEmpty, digest == "sha256:" + sha256Hex(text) else { return nil }
        self.title = title
        self.chat = chat
        self.expiresAt = expiresAt
        self.text = text
        self.digest = digest
        self.request = request
    }
}

/// Why there is no request to show here. Review is then the only button.
public enum NoRequest: String, Error, CaseIterable, Sendable {
    /// It waits no longer.
    case notWaiting = "not_waiting"
    /// The gateway could not show it from its log.
    case cannotShow = "cannot_show"
    /// The login that the secret belongs to has ended.
    case signIn = "sign_in"
    /// This app holds no reading secret that it can use now.
    case notSetUp = "not_set_up"
    /// The gateway could not be reached, or could not answer now.
    case unreachable
    /// It is longer than an extension may hold.
    case tooLong = "too_long"
    /// It changed each time it was fetched, or is not the one that the
    /// notification came with.
    case changed
    /// Previews are turned off for Mitzo in the phone's settings.
    case previewsOff = "previews_off"
    /// The Watch could not reach the iPhone.
    case noPhone = "no_phone"
    /// The gateway's reply was not one this app knows.
    case unexpected

    /// What the opened notification says in place of the request.
    public var words: String {
        switch self {
        case .notWaiting: return "This no longer waits for an answer."
        case .cannotShow: return "Mitzo cannot show this request here. Review opens it."
        case .signIn: return "Sign in to Mitzo again to answer from here."
        case .notSetUp: return "Open Mitzo once on this phone to answer from here."
        case .unreachable: return "Your phone could not get the request from Mitzo. Review opens it."
        case .tooLong: return "This request is too long for a notification. Review shows all of it."
        case .changed: return "The request has changed. Review shows it as it is now."
        case .previewsOff:
            return "Previews are off for this app in Settings, Notifications, so you cannot answer from here."
        case .noPhone: return "Your Watch could not reach your iPhone."
        case .unexpected: return "Mitzo sent something this app does not know. Review opens the request."
        }
    }

    /// The same on the Watch, which has no Review.
    public var watchWords: String {
        let there = " Open it on your iPhone."
        switch self {
        case .notWaiting: return words
        case .cannotShow: return "Mitzo cannot show this request here." + there
        case .signIn: return "Sign in to Mitzo again on your iPhone to answer from here."
        case .notSetUp: return "Open Mitzo once on your iPhone to answer from here."
        case .unreachable: return "Your iPhone could not get the request from Mitzo." + there
        case .tooLong: return "This request is too long for a notification." + there
        case .changed: return "The request has changed." + there
        case .previewsOff:
            return "Previews are off for this app in your iPhone's settings, so you cannot answer from here."
        case .noPhone: return words + " Answer it there."
        case .unexpected: return "Mitzo sent something this app does not know." + there
        }
    }
}

/// The longest text an extension takes, in bytes, because iOS ends one that
/// uses much memory. One tool call's arguments are at most 256 KiB, so this
/// is some fifteen of the largest.
let longestText = 4 * 1024 * 1024

/// Fetches the waiting approval of Needs-you item `item`, in as many parts as
/// it has, and checks that the parts are one whole text. While the gateway's
/// list is behind its log, as after a restart, it asks again every `wait`
/// seconds, so the caller sets a deadline.
public func fetchRequest(
    item: String, store: any SecretStore, transport: any Transport, wait: TimeInterval = 1
) async -> Result<ApprovalRequest, NoRequest> {
    guard let secret = try? store.read(.reads),
          let url = URL(string: secret.origin + "/api/phone/request") else { return .failure(.notSetUp) }
    // A text that changes between two parts is fetched again from the start.
    var changes = 0
    while changes < 3 {
        switch await fetchOnce(item: item, url: url, secret: secret.secret, transport: transport) {
        case .whole(let r): return .success(r)
        case .none(let why): return .failure(why)
        case .again: changes += 1
        case .behind:
            guard await pause(wait) else { return .failure(.unreachable) }
        }
    }
    return .failure(.changed)
}

private enum Fetched {
    case whole(ApprovalRequest)
    case none(NoRequest)
    case again
    /// The gateway cannot tell yet.
    case behind
}

private func fetchOnce(
    item: String, url: URL, secret: String, transport: any Transport
) async -> Fetched {
    var bytes = Data()
    var digest: String?
    while true {
        guard !Task.isCancelled else { return .none(.unreachable) }
        let ask: [String: Any] = ["item": item, "from": bytes.count]
        guard let body = try? JSONSerialization.data(withJSONObject: ask) else { return .none(.unexpected) }
        guard case .reply(let status, let data) = await transport.post(url, bearer: secret, body: body) else {
            return .none(.unreachable)
        }
        switch status {
        case 200: break
        case 401: return .none(.signIn)
        // Our place in it is no longer one: the text became shorter.
        case 400 where !bytes.isEmpty: return .again
        case 503 where refusalCode(data) == "index_behind": return .behind
        case 500...: return .none(.unreachable)
        default: return .none(.unexpected)
        }
        guard let part = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              let waiting = part["waiting"] as? Bool else { return .none(.unexpected) }
        guard waiting else { return .none(.notWaiting) }
        if part["cannot_show"] is String { return .none(.cannotShow) }
        guard let title = part["title"] as? String,
              let chat = part["chat"] as? String,
              let expiresAt = (part["expires_at"] as? NSNumber)?.doubleValue,
              let text = part["text"] as? String,
              let length = (part["length"] as? NSNumber)?.intValue,
              let now = part["digest"] as? String else { return .none(.unexpected) }
        guard digest == nil || digest == now else { return .again }
        digest = now
        guard length <= longestText else { return .none(.tooLong) }
        bytes.append(contentsOf: text.utf8)
        if let next = (part["next"] as? NSNumber)?.intValue {
            // Each part starts where the last one ended, and none is empty.
            guard next == bytes.count, !text.isEmpty, next < length else { return .none(.unexpected) }
            continue
        }
        guard bytes.count == length,
              let object = part["request"] as? [String: Any],
              let request = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]),
              let whole = ApprovalRequest(
                  title: title, chat: chat, expiresAt: expiresAt,
                  text: String(decoding: bytes, as: UTF8.self), digest: now,
                  request: String(decoding: request, as: UTF8.self))
        else { return .none(.unexpected) }
        return .whole(whole)
    }
}
