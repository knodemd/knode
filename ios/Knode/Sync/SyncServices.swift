import Foundation
import KnodeCloudMirror
import KnodeCore

/// What `SyncCenter` gets from outside: the core, the Keychain and iCloud. The tests give others.
struct SyncServices: Sendable {
    var secrets: any SecretStore = DeviceKeychain()
    /// Nil in a build without iCloud.
    var sharedPhrase: (any SharedPhrase)?
    /// The folder of the iCloud of the person, or nil in a build without it.
    var mirror: @Sendable (_ folder: URL, _ state: URL) -> CloudMirror? = { _, _ in nil }
    var newPhrase: @Sendable () -> String = { newRecoveryPhrase() }
    var newDevice: @Sendable () -> String = { newSyncDevice() }
    /// What lets a download the person started go on without the app in front.
    var continuedWork: @MainActor @Sendable () -> any ContinuedWork = { SystemContinuedWork() }
    var readLink: @Sendable (String) throws -> TeamInviteLink = { try readInviteLink(link: $0) }
    var readCode: @Sendable (String) throws -> DeviceCode = { try readDeviceCode(code: $0) }
    /// Asks another device of the person to let this one in. It waits for the server.
    var connect: @Sendable (_ code: String, _ name: String, _ phrase: String?) throws -> any DeviceConnectionProtocol = {
        try DeviceConnection.ask(code: $0, deviceName: $1, currentPhrase: $2)
    }
    var server: @Sendable (_ phrase: String, _ notes: String, _ url: String, _ device: String, _ name: String) throws -> any KnodeSyncProtocol = {
        try KnodeSync.throughServer(phrase: $0, notes: $1, url: $2, device: $3, deviceName: $4)
    }
    var folder: @Sendable (_ phrase: String, _ notes: String, _ folder: String) throws -> any KnodeSyncProtocol = {
        try KnodeSync.throughFolder(phrase: $0, notes: $1, folder: $2)
    }

    /// Those of the app.
    static func live(_ bundle: Bundle = .main) -> SyncServices {
        guard let container = CloudKitStore.container(of: bundle) else { return SyncServices() }
        let group = (bundle.object(forInfoDictionaryKey: "KnodeKeychainGroup") as? String).flatMap { $0.isEmpty ? nil : $0 }
        return SyncServices(sharedPhrase: PhraseKeychain(group: group), mirror: { folder, state in
            CloudKitStore(container: container, state: state.appending(path: "engine.json"))
                .map { CloudMirror(folder: folder, state: state.appending(path: "mirror", directoryHint: .isDirectory), store: $0) }
        })
    }
}
