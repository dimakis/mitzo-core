import Foundation

// How the Watch app gets a request that did not come whole with its
// notification. The Watch holds no secret, so it asks the iPhone, and the
// iPhone asks the gateway. Only text travels here: an answer is a button of
// the notification, and iOS gives that to the app on the iPhone.

/// What the Watch asks the iPhone for: the request of Needs-you item `item`,
/// from byte `from` of its text on.
public struct RelayAsk: Equatable, Sendable {
    public let item: String
    public let from: Int
    /// The digest of the parts before this one; nil for the first.
    public let digest: String?

    public init(item: String, from: Int = 0, digest: String? = nil) {
        self.item = item
        self.from = from
        self.digest = digest
    }

    public init?(message: [String: Any]) {
        guard let item = message["item"] as? String, let from = message["from"] as? Int, from >= 0 else { return nil }
        self.init(item: item, from: from, digest: message["digest"] as? String)
    }

    public var message: [String: Any] {
        var out: [String: Any] = ["item": item, "from": from]
        out["digest"] = digest
        return out
    }
}

/// One part of a request's text, in bytes: a part can end inside a character.
public struct RelayPart: Equatable, Sendable {
    struct Head: Codable, Equatable, Sendable {
        let title: String
        let chat: String
        let expiresAt: Double
        let digest: String
        let request: String
        let length: Int
    }

    let head: Head
    let bytes: Data
}

public enum RelayReply: Equatable, Sendable {
    case part(RelayPart)
    case none(NoRequest)
    /// The request is not the one that the earlier parts are of.
    case again

    public init(message: [String: Any]) {
        if let head = (message["head"] as? Data).flatMap({ try? JSONDecoder().decode(RelayPart.Head.self, from: $0) }),
           let bytes = message["text"] as? Data {
            self = .part(RelayPart(head: head, bytes: bytes))
        } else if message["again"] as? Bool == true {
            self = .again
        } else {
            self = .none((message["none"] as? String).flatMap(NoRequest.init(rawValue:)) ?? .unexpected)
        }
    }

    public var message: [String: Any] {
        switch self {
        case .part(let p):
            guard let head = try? JSONEncoder().encode(p.head) else { return ["none": NoRequest.unexpected.rawValue] }
            return ["head": head, "text": p.bytes]
        case .none(let why): return ["none": why.rawValue]
        case .again: return ["again": true]
        }
    }
}

/// The iPhone's side: fetches a request once and hands it over in parts.
public actor PhoneRelay {
    /// A message between the two apps is at most 64 KiB, with its names.
    static let most = 32 * 1024

    private let fetch: @Sendable (String) async -> Result<ApprovalRequest, NoRequest>
    private var kept: (item: String, request: ApprovalRequest)?

    public init(fetch: @escaping @Sendable (String) async -> Result<ApprovalRequest, NoRequest>) {
        self.fetch = fetch
    }

    public func reply(to ask: RelayAsk) async -> RelayReply {
        let request: ApprovalRequest
        // The first part is always fetched: a kept one could be old.
        if ask.from > 0, let kept, kept.item == ask.item {
            request = kept.request
        } else {
            switch await fetch(ask.item) {
            case .success(let r): request = r
            case .failure(let why): return .none(why)
            }
            kept = (ask.item, request)
        }
        let length = request.text.utf8.count
        guard ask.digest ?? request.digest == request.digest, ask.from < length else { return .again }
        let head = RelayPart.Head(
            title: request.title, chat: request.chat, expiresAt: request.expiresAt,
            digest: request.digest, request: request.request, length: length)
        return .part(RelayPart(head: head, bytes: Data(request.text.utf8.dropFirst(ask.from).prefix(Self.most))))
    }

    /// The request the Watch was last given for `item`: for an answer to a
    /// notification that came without one.
    public func given(for item: String) -> Carried? {
        kept.flatMap { $0.item == item ? Carried($0.request, changed: false) : nil }
    }
}

/// The Watch's side: asks for every part and checks that they are one whole
/// text. `ask` gives nil when the iPhone could not be reached.
public func fetchFromPhone(
    item: String, ask: @Sendable (RelayAsk) async -> RelayReply?
) async -> Result<ApprovalRequest, NoRequest> {
    // A text that changes between two parts is asked for again from the start.
    retry: for _ in 0..<3 {
        var bytes = Data()
        var digest: String?
        while true {
            guard !Task.isCancelled,
                  let reply = await ask(RelayAsk(item: item, from: bytes.count, digest: digest)) else {
                return .failure(.noPhone)
            }
            switch reply {
            case .none(let why): return .failure(why)
            case .again: continue retry
            case .part(let p):
                guard digest == nil || digest == p.head.digest else { continue retry }
                digest = p.head.digest
                bytes.append(p.bytes)
                guard !p.bytes.isEmpty, bytes.count <= p.head.length else { return .failure(.unexpected) }
                if bytes.count < p.head.length { continue }
                let whole = ApprovalRequest(
                    title: p.head.title, chat: p.head.chat, expiresAt: p.head.expiresAt,
                    text: String(decoding: bytes, as: UTF8.self), digest: p.head.digest, request: p.head.request)
                return whole.map { .success($0) } ?? .failure(.unexpected)
            }
        }
    }
    return .failure(.changed)
}

/// The request of a notification on the Watch: the one that came with it, or
/// else from the iPhone, and then only if it is still that one.
public func watchRequest(
    of userInfo: [AnyHashable: Any], ask: @Sendable (RelayAsk) async -> RelayReply?
) async -> Result<(Carried, ApprovalRequest), NoRequest> {
    if let why = Shown.problem(in: userInfo) { return .failure(why) }
    let carried = Carried(userInfo: userInfo)
    if let carried, let whole = carried.whole { return .success((carried, whole)) }
    guard carried?.text == nil, let item = userInfo["key"] as? String else { return .failure(.unexpected) }
    return await fetchFromPhone(item: item, ask: ask).flatMap { fetched in
        guard let carried else { return .success((Carried(fetched, changed: false), fetched)) }
        return carried.matches(fetched) ? .success((carried, fetched)) : .failure(.changed)
    }
}
