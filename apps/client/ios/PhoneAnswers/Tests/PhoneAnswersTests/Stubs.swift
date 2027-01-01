import Foundation
import XCTest
@testable import PhoneAnswers

let origin = "https://mac.example-tailnet.ts.net:8643"

/// The secrets in memory.
final class MemoryStore: SecretStore, @unchecked Sendable {
    var kept: [SecretUse: StoredSecret] = [:]
    var broken = false

    static func ready() -> MemoryStore {
        let s = MemoryStore()
        for use in SecretUse.allCases {
            s.kept[use] = StoredSecret(origin: origin, secret: "the-\(use.rawValue)-secret")
        }
        return s
    }

    func read(_ use: SecretUse) throws -> StoredSecret? {
        if broken { throw SecretError.store(-25308) }
        return kept[use]
    }

    func write(_ secret: StoredSecret, for use: SecretUse) throws {
        if broken { throw SecretError.store(-25308) }
        kept[use] = secret
    }
}

/// Gives the replies it was told to, in order, and keeps what it was sent.
final class StubTransport: Transport, @unchecked Sendable {
    struct Sent {
        let url: String
        let bearer: String
        let body: [String: Any]
    }

    private let lock = NSLock()
    private var replies: [PostResult]
    private var all: [Sent] = []

    init(_ replies: [PostResult]) { self.replies = replies }

    var sent: [Sent] { lock.withLock { all } }

    func post(_ url: URL, bearer: String, body: Data) async -> PostResult {
        let object = (try? JSONSerialization.jsonObject(with: body)) as? [String: Any] ?? [:]
        return lock.withLock {
            all.append(Sent(url: url.absoluteString, bearer: bearer, body: object))
            return replies.isEmpty ? .notSent("no_more_replies") : replies.removeFirst()
        }
    }
}

func reply(_ object: [String: Any], status: Int = 200) -> PostResult {
    .reply(status: status, body: (try? JSONSerialization.data(withJSONObject: object)) ?? Data())
}

/// As text, to compare.
func json(_ object: [String: Any]) -> String {
    let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
    return String(decoding: data ?? Data(), as: UTF8.self)
}

func refused(_ status: Int, _ code: String) -> PostResult {
    reply(["gateway": ["code": code]], status: status)
}

func digest(_ text: String) -> String { "sha256:" + sha256Hex(text) }

/// What an answer sends back: the gateway's own shape.
func named(_ text: String) -> [String: Any] {
    [
        "session": "s1", "approval": "7",
        "asked": ["op": "o1", "at": "12.0", "arguments": "sha256:aa"],
        "earlier": [] as [Any], "text": digest(text),
    ]
}

/// One part of `text`, from byte `from` and at most `most` bytes long, as the
/// gateway sends it.
func part(of text: String, from: Int = 0, most: Int = 256 * 1024, title: String = "Approve Bash?") -> PostResult {
    let bytes = Array(text.utf8)
    let end = min(bytes.count, from + most)
    var out: [String: Any] = [
        "waiting": true, "title": title, "chat": "Fix the login test", "expires_at": 1_798_900_000_000,
        "text": String(decoding: bytes[from..<end], as: UTF8.self),
        "next": end == bytes.count ? NSNull() : end as Any,
        "length": bytes.count, "digest": digest(text),
    ]
    if end == bytes.count { out["request"] = named(text) }
    return reply(out)
}

func whole(_ text: String) throws -> ApprovalRequest {
    try XCTUnwrap(ApprovalRequest(
        title: "Approve Bash?", chat: "Fix the login test", expiresAt: 1_798_900_000_000,
        text: text, digest: digest(text), request: json(named(text))))
}

/// Every kind of approval, as the gateway writes it.
let kinds: [(String, String)] = [
    ("a shell command", "make\n  make install\nDirectory: /w\nAgent's reason: Builds it"),
    ("a file write", "File: /w/a.txt\nContent:\n  one\n  two"),
    ("a Mitzo tool", "item: a1\ntitle: Ship it"),
    ("a tool that always asks", "account: work\nmodel: m"),
    ("one that releases earlier calls",
     "rm a\n\nApproving this also clears the warning on the earlier calls below. "
        + "Each may have run only in part.\n\nEarlier call 1 of 1: Bash, unknown\nrm b"),
]
