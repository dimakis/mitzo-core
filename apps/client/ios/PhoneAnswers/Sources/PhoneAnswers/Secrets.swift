import Foundation

/// The phone's two secrets for answering from a notification (docs/app.md,
/// section 4.3). Neither is the device's login, and each does one thing at the
/// gateway. The phone makes them; the gateway is given only their digests.
public enum SecretUse: String, CaseIterable, Sendable {
    /// Reads a waiting approval. The app and its extensions have it.
    case reads
    /// Approves once or rejects. Only the app has it.
    case answers
}

/// A secret with the gateway it is for, so that an extension, which has no
/// other settings, knows where to ask.
public struct StoredSecret: Codable, Equatable, Sendable {
    public let origin: String
    /// As it is sent in the `Authorization` header.
    public let secret: String

    public init(origin: String, secret: String) {
        self.origin = origin
        self.secret = secret
    }

    /// 32 random bytes, in base64url.
    static func new(origin: String) -> StoredSecret {
        var random = SystemRandomNumberGenerator()
        let bytes = Data((0..<32).map { _ in UInt8.random(in: .min ... .max, using: &random) })
        let text = bytes.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
        return StoredSecret(origin: origin, secret: text)
    }
}

public enum SecretError: Error, Equatable {
    /// The Keychain refused, with its status. Before the first unlock after a
    /// restart that is -25308.
    case store(Int32)
    /// The app was built without its Keychain groups.
    case notConfigured
}

/// Where the secrets are. `read` gives nil only when there is none: a store
/// that cannot be read throws, so that a secret in use is never replaced by
/// mistake.
public protocol SecretStore: Sendable {
    func read(_ use: SecretUse) throws -> StoredSecret?
    func write(_ secret: StoredSecret, for use: SecretUse) throws
}

/// The origin of the address the app loads, which is what the secrets are
/// for. Nil if it is not one to send a secret to.
public func gatewayOrigin(_ url: URL) -> String? {
    guard url.scheme == "https", let host = url.host, !host.isEmpty else { return nil }
    return "https://" + host + (url.port.map { ":\($0)" } ?? "")
}

/// What the gateway is given when the phone registers for push: the SHA-256
/// of each secret's text, as 64 lowercase hexadecimal digits.
public struct SecretDigests: Equatable, Sendable {
    public let reads: String
    public let answers: String
}

/// The digests of this phone's secrets for the gateway at `origin`. It makes
/// the secrets the first time, and again if the gateway's address changed.
public func secretDigests(for origin: String, in store: any SecretStore) throws -> SecretDigests {
    func digest(_ use: SecretUse) throws -> String {
        if let kept = try store.read(use), kept.origin == origin { return sha256Hex(kept.secret) }
        let made = StoredSecret.new(origin: origin)
        try store.write(made, for: use)
        return sha256Hex(made.secret)
    }
    return SecretDigests(reads: try digest(.reads), answers: try digest(.answers))
}
