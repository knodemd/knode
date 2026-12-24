import Foundation
import KnodeCloudMirror
import Security

/// Where the recovery phrase and the ids of this device are kept.
protocol SecretStore: Sendable {
    func read(_ name: String) throws -> String?
    func write(_ value: String, as name: String) throws
    func remove(_ name: String) throws
}

/// The Keychain of this device. Nothing here goes to another device, in a backup or in iCloud: a
/// phone restored from a backup is another device and asks for the phrase.
struct DeviceKeychain: SecretStore {
    var service = "md.knode.sync"

    private func item(_ name: String) -> [CFString: Any] {
        [kSecClass: kSecClassGenericPassword, kSecAttrService: service, kSecAttrAccount: name, kSecAttrSynchronizable: false]
    }

    func read(_ name: String) throws -> String? {
        var found: CFTypeRef?
        let query = item(name).merging([kSecReturnData: true, kSecMatchLimit: kSecMatchLimitOne]) { $1 }
        switch SecItemCopyMatching(query as CFDictionary, &found) {
        case errSecSuccess: return (found as? Data).flatMap { String(data: $0, encoding: .utf8) }
        case errSecItemNotFound: return nil
        case let status: throw failure(status)
        }
    }

    func write(_ value: String, as name: String) throws {
        let kept: [CFString: Any] = [
            kSecValueData: Data(value.utf8),
            // Sync also runs in the background, with the screen locked.
            kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        var status = SecItemAdd(item(name).merging(kept) { $1 } as CFDictionary, nil)
        if status == errSecDuplicateItem { status = SecItemUpdate(item(name) as CFDictionary, kept as CFDictionary) }
        guard status == errSecSuccess else { throw failure(status) }
    }

    func remove(_ name: String) throws {
        let status = SecItemDelete(item(name) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw failure(status) }
    }

    private func failure(_ status: OSStatus) -> SyncProblem {
        SyncProblem("keychain", String(localized: "The Keychain of this device doesn't answer (\(Int(status)))"))
    }
}

/// The recovery phrase in iCloud Keychain, which the person's other Apple devices see.
protocol SharedPhrase: Sendable {
    func phrase() throws -> String?
    /// Never replaces another one: it throws `PhraseKeychain.Failure.another`.
    func save(_ phrase: String) throws
}

extension PhraseKeychain: SharedPhrase {}
