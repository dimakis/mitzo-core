#if canImport(Security)
import Foundation
import Security

/// The secrets in the Keychain: for this device only, so that no backup
/// carries them, and readable from the first unlock after a restart, because
/// an answer from the Watch runs on a phone that is locked.
public struct KeychainStore: SecretStore {
    private let service = "dev.mitzo.phone-answers"
    private let groups: [SecretUse: String]

    /// The groups are named in the target's Info.plist. An extension names
    /// only the shared one, and iOS would not let it open the app's own.
    public init(bundle: Bundle = .main) {
        var groups: [SecretUse: String] = [:]
        groups[.reads] = bundle.object(forInfoDictionaryKey: "MitzoReadsKeychainGroup") as? String
        groups[.answers] = bundle.object(forInfoDictionaryKey: "MitzoAnswersKeychainGroup") as? String
        self.groups = groups
    }

    private func query(_ use: SecretUse) throws -> [String: Any] {
        guard let group = groups[use], !group.isEmpty else { throw SecretError.notConfigured }
        return [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: use.rawValue,
            kSecAttrAccessGroup as String: group,
        ]
    }

    public func read(_ use: SecretUse) throws -> StoredSecret? {
        var q = try query(use)
        q[kSecReturnData as String] = true
        q[kSecMatchLimit as String] = kSecMatchLimitOne
        var found: CFTypeRef?
        let status = SecItemCopyMatching(q as CFDictionary, &found)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let data = found as? Data else { throw SecretError.store(status) }
        // One that does not decode is of no use to anybody: as if there were none.
        return try? JSONDecoder().decode(StoredSecret.self, from: data)
    }

    public func write(_ secret: StoredSecret, for use: SecretUse) throws {
        let q = try query(use)
        let value: [String: Any] = [
            kSecValueData as String: try JSONEncoder().encode(secret),
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        var status = SecItemUpdate(q as CFDictionary, value as CFDictionary)
        if status == errSecItemNotFound {
            status = SecItemAdd(q.merging(value) { _, new in new } as CFDictionary, nil)
        }
        guard status == errSecSuccess else { throw SecretError.store(status) }
    }
}
#endif
