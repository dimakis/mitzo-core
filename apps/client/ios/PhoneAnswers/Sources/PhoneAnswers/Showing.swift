import Foundation

/// The most bytes of text put in the notification itself. Apple names no
/// limit for it. A longer text is left out, and the view fetches it.
public let inlineText = 16 * 1024

/// What the service extension adds to a notification's `userInfo`. As text:
/// Capacitor drops all of `userInfo` if it holds a type it does not know.
public struct Carried: Codable, Equatable, Sendable {
    static let key = "mitzo_request"
    static let problemKey = "mitzo_problem"

    public let title: String
    public let chat: String
    public let expiresAt: Double
    public let digest: String
    public let request: String
    /// Nil if it is longer than ``inlineText``.
    public let text: String?
    /// The request changed before an answer arrived, and this is the new one.
    public let changed: Bool

    init(_ r: ApprovalRequest, changed: Bool) {
        title = r.title
        chat = r.chat
        expiresAt = r.expiresAt
        digest = r.digest
        request = r.request
        text = r.text.utf8.count <= inlineText ? r.text : nil
        self.changed = changed
    }

    public init?(userInfo: [AnyHashable: Any]) {
        guard let s = userInfo[Self.key] as? String,
              let c = try? JSONDecoder().decode(Carried.self, from: Data(s.utf8)) else { return nil }
        self = c
    }

    /// The whole request, if its text came with it and is the right one.
    public var whole: ApprovalRequest? {
        text.flatMap {
            ApprovalRequest(title: title, chat: chat, expiresAt: expiresAt,
                            text: $0, digest: digest, request: request)
        }
    }

    /// Whether `fetched` is the request this notification came with. An
    /// answer sends the `request` from here, so it must be the one shown.
    public func matches(_ fetched: ApprovalRequest) -> Bool {
        digest == fetched.digest && request == fetched.request
    }
}

/// What a notification says once its request was fetched.
public struct Shown: Equatable, Sendable {
    public let title: String
    public let chat: String
    public let body: String
    /// Added to the notification's `userInfo`.
    public let added: [String: String]

    public init(_ r: ApprovalRequest, changed: Bool = false, now: Date = Date()) throws {
        title = r.title
        chat = r.chat
        let first = changed ? "The request has changed. Nothing was decided.\n\n" : ""
        body = first + opening(of: r.text) + "\n\n" + expiry(r.expiresAt, now: now, counting: false)
        let data = try JSONEncoder().encode(Carried(r, changed: changed))
        added = [Carried.key: String(decoding: data, as: UTF8.self)]
    }

    /// Why there is no request, for the opened notification to say. What the
    /// push itself said stays on the closed one.
    public static func problem(_ why: NoRequest) -> [String: String] { [Carried.problemKey: why.rawValue] }

    public static func problem(in userInfo: [AnyHashable: Any]) -> NoRequest? {
        (userInfo[Carried.problemKey] as? String).flatMap(NoRequest.init(rawValue:))
    }
}

/// The start of a text, for the closed notification: iOS shows a few lines of
/// it, and no answer is offered there. That something is left out is said.
func opening(of text: String, most: Int = 1_000) -> String {
    guard text.count > most else { return text }
    return text.prefix(most) + "…\n\nThis is only the start. Open it to see all of it."
}

/// When a request expires, in the phone's own time zone. In the last hour it
/// counts the minutes, unless the words will stand for longer than that is
/// true.
public func expiry(
    _ milliseconds: Double, now: Date = Date(), counting: Bool = true,
    calendar: Calendar = .current, locale: Locale = .current
) -> String {
    let at = Date(timeIntervalSince1970: milliseconds / 1000)
    let left = at.timeIntervalSince(now)
    if left <= 0 { return "Expired" }
    if counting, left < 3600 {
        let minutes = Int(left / 60)
        return minutes < 1 ? "Expires in less than a minute"
            : "Expires in \(minutes) minute\(minutes == 1 ? "" : "s")"
    }
    func format(_ set: (DateFormatter) -> Void) -> String {
        let f = DateFormatter()
        f.calendar = calendar
        f.timeZone = calendar.timeZone
        f.locale = locale
        set(f)
        return f.string(from: at)
    }
    let time = format { $0.dateStyle = .none; $0.timeStyle = .short }
    let days = calendar.dateComponents(
        [.day], from: calendar.startOfDay(for: now), to: calendar.startOfDay(for: at)).day
    switch days {
    case 0: return "Expires today, \(time)"
    case 1: return "Expires tomorrow, \(time)"
    default: return "Expires \(format { $0.setLocalizedDateFormatFromTemplate("EEEdMMM") }), \(time)"
    }
}
