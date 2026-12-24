import Foundation
import KnodeCloudMirror
import Observation

/// Where the recovery phrase is kept for the other Apple devices of the person.
protocol PhraseStore: Sendable {
    func phrase() throws -> String?
    func save(_ phrase: String) throws
}

extension PhraseKeychain: PhraseStore {}

/// The iCloud of the person, as the way their spaces reach their other devices.
///
/// Knode Service writes every change, encrypted, in a folder of the Knode home. While the app runs,
/// it keeps that folder the same as the private iCloud database of the person; while it does not,
/// changes wait in the folder.
@MainActor
@Observable
final class CloudSync {
    /// Whether this build can use iCloud: it needs a container and its entitlements.
    let isOffered: Bool
    /// The folder the service syncs through.
    let folder: URL
    private(set) var state = MirrorState.off

    @ObservationIgnored let phrases: any PhraseStore
    @ObservationIgnored private let mirror: CloudMirror?
    @ObservationIgnored private var following: Task<Void, Never>?

    /// - Parameter store: iCloud, or nil in a build without it.
    init(home: KnodeHome, store: (any RemoteStore)?, phrases: any PhraseStore) {
        folder = home.url.appending(path: "icloud/files", directoryHint: .isDirectory)
        isOffered = store != nil
        self.phrases = phrases
        mirror = store.map { CloudMirror(folder: home.url.appending(path: "icloud/files", directoryHint: .isDirectory),
                                         state: home.url.appending(path: "icloud/state", directoryHint: .isDirectory), store: $0) }
    }

    /// The iCloud of this build, if it has one.
    static func live(home: KnodeHome = .current) -> CloudSync {
        let state = home.url.appending(path: "icloud/engine.json")
        let store = CloudKitStore.container().flatMap { CloudKitStore(container: $0, state: state) }
        let group = Bundle.main.object(forInfoDictionaryKey: "KnodeKeychainGroup") as? String
        return CloudSync(home: home, store: store, phrases: PhraseKeychain(group: group.flatMap { $0.isEmpty ? nil : $0 }))
    }

    /// Starts, or goes on where it was.
    func start() async throws {
        guard let mirror else { return }
        if following == nil {
            let states = await mirror.states()
            following = Task { [weak self] in
                for await state in states {
                    guard let self else { return }
                    if self.state != state { self.state = state }
                }
            }
        }
        try FileManager.default.createDirectory(at: folder.deletingLastPathComponent(), withIntermediateDirectories: true)
        try await mirror.start()
        state = await mirror.state
    }

    /// Brings and sends everything there is now.
    func syncNow() async {
        guard let mirror else { return }
        await mirror.syncNow()
        state = await mirror.state
    }

    func stop() async {
        await mirror?.stop()
        state = .off
    }

    /// After iCloud was emptied, or signed in to another Apple Account: copies everything there.
    /// Only the person's yes calls it.
    func startAgain() async throws {
        guard let mirror else { return }
        try await mirror.startAgain()
        state = await mirror.state
    }

    /// Whether another device already keeps spaces of Knode in this iCloud.
    var holdsSpaces: Bool {
        let spaces = folder.appending(path: "spaces", directoryHint: .isDirectory)
        let found = (try? FileManager.default.contentsOfDirectory(at: spaces, includingPropertiesForKeys: nil)) ?? []
        return found.contains { FileManager.default.fileExists(atPath: $0.appending(path: "space.json").path(percentEncoded: false)) }
    }

    /// What keeps iCloud from working until the person does something, in one sentence.
    var problem: String? {
        switch state {
        case .off, .idle, .syncing, .offline: nil
        case .noAccount: String(localized: "This Mac is not signed in to iCloud, or iCloud is off for Knode. Turn it on in System Settings, under your name.")
        case .quotaFull: String(localized: "Your iCloud storage is full. Your notes are safe on this Mac and wait until there is room.")
        case .needsAttention(.otherAccount): String(localized: "This Mac is signed in to another Apple Account now. Knode has stopped so nothing goes to the wrong place.")
        case .needsAttention(.erased): String(localized: "What Knode kept in your iCloud was deleted. Your notes are still on this Mac, and Knode has stopped sending them.")
        case .needsAttention(.folder): String(localized: "Knode cannot write what it needs on this Mac. Check that the disk is not full.")
        case .needsAttention(.refused): String(localized: "iCloud did not take some changes. They are safe on this Mac, and Knode tries again.")
        }
    }

    /// Whether going on takes the person's yes.
    var asksToStartAgain: Bool { state == .needsAttention(.otherAccount) || state == .needsAttention(.erased) }

    /// How many files wait for iCloud, or nil while it can be reached.
    var waitingOffline: Int? {
        if case .offline(let waiting) = state { waiting } else { nil }
    }

    var isMoving: Bool {
        if case .syncing(let sending, let bringing) = state { sending + bringing > 0 } else { false }
    }
}
