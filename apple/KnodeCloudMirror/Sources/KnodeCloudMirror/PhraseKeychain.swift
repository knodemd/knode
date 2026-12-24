import Foundation
import Security

/// The recovery phrase in iCloud Keychain, so another Apple device of the person joins with
/// nothing to type. iCloud Keychain is encrypted end to end between their devices. Whoever calls
/// `save` tells the person first.
///
/// Knode for Mac and for iPhone are two apps: they see the same item only with an access group both
/// have in their keychain entitlement.
public struct PhraseKeychain: Sendable {
    public enum Failure: Error, Equatable {
        /// There is another phrase already: this person has two accounts. Nothing was changed.
        case another
        /// What the keychain answered.
        case keychain(OSStatus)
    }

    private let service: String
    private let group: String?

    public init(service: String = "md.knode.recovery-phrase", group: String? = nil) {
        self.service = service
        self.group = group
    }

    /// The phrase, or nil when there is none on this device yet.
    public func phrase() throws -> String? {
        var found: CFTypeRef?
        let query = item.merging([kSecReturnData: true, kSecMatchLimit: kSecMatchLimitOne]) { $1 }
        switch SecItemCopyMatching(query as CFDictionary, &found) {
        case errSecSuccess: return (found as? Data).flatMap { String(data: $0, encoding: .utf8) }
        case errSecItemNotFound: return nil
        case let status: throw Failure.keychain(status)
        }
    }

    /// Keeps the phrase on every device of the person. One that is there is never replaced.
    public func save(_ phrase: String) throws {
        let new = item.merging([
            kSecValueData: Data(phrase.utf8),
            kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlock,
        ]) { $1 }
        switch SecItemAdd(new as CFDictionary, nil) {
        case errSecSuccess: return
        case errSecDuplicateItem: if try self.phrase() != phrase { throw Failure.another }
        case let status: throw Failure.keychain(status)
        }
    }

    /// Takes it out of iCloud Keychain, on every device.
    public func remove() throws {
        let status = SecItemDelete(item as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw Failure.keychain(status) }
    }

    var item: [CFString: Any] {
        var item: [CFString: Any] = [
            kSecClass: kSecClassGenericPassword,
            kSecAttrService: service,
            kSecAttrAccount: "knode",
            kSecAttrSynchronizable: true,
            kSecUseDataProtectionKeychain: true,
        ]
        if let group { item[kSecAttrAccessGroup] = group }
        return item
    }
}
