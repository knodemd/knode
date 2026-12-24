import CloudKit
import CryptoKit
import Foundation
import Network

/// The private iCloud database of the person, through `CKSyncEngine`, which decides when to sync,
/// waits for the network and tries again what iCloud asks to try later.
///
/// Each file is a record named after its path in a zone of its own, `Knode`, with its bytes as an
/// asset. An asset comes with its record whether it is wanted or not, so a big file is two: its
/// bytes in a second zone, `KnodeFiles`, that is never fetched as a whole, and then a record
/// without them in the first, which tells the other devices that it is there.
///
/// It needs the iCloud entitlement for its container and remote notifications: see
/// `apple/README.md`. Without a container id there is no store.
public actor CloudKitStore: RemoteStore, CKSyncEngineDelegate {
    private static let main = CKRecordZone.ID(zoneName: "Knode")
    private static let big = CKRecordZone.ID(zoneName: "KnodeFiles")
    private static let type = "KnodeFile"
    private static let content = "content"
    private static let isBig = "big"

    private let container: CKContainer
    private let stateFile: URL
    private var kept: Kept
    private var engine: CKSyncEngine?
    private var mirror: (any RemoteStoreDelegate)?
    private var network: NWPathMonitor?
    private var isSignedOut = false
    /// Whether the mirror knows whose iCloud this is. Without it nothing goes up.
    private var isTold = false
    private var askedForZones = false
    private var fetchFailed = false

    /// What must outlive the app. The mirror keeps what it did with a change before the engine
    /// gives the state that says it was fetched.
    private struct Kept: Codable {
        var engine: CKSyncEngine.State.Serialization?
        /// The zones were there. When they are not any more, someone deleted them.
        var hasZones = false
    }

    /// `container` is the id of the iCloud container of this build, such as the value of
    /// `KnodeICloudContainer` in its Info.plist. Nil when it has none: iCloud is not offered.
    public init?(container: String?, state: URL) {
        guard let id = Self.usable(container) else { return nil }
        self.container = CKContainer(identifier: id)
        stateFile = state
        kept = Self.read(state)
    }

    /// The container id of a build, or nil when it has none.
    public static func container(of bundle: Bundle = .main) -> String? {
        usable(bundle.object(forInfoDictionaryKey: "KnodeICloudContainer") as? String)
    }

    static func usable(_ id: String?) -> String? {
        guard let id = id?.trimmingCharacters(in: .whitespaces), id.hasPrefix("iCloud."), id.count > 7 else { return nil }
        return id
    }

    private static func read(_ file: URL) -> Kept {
        (try? Data(contentsOf: file)).flatMap { try? JSONDecoder().decode(Kept.self, from: $0) } ?? Kept()
    }

    private func keep() {
        try? FileManager.default.createDirectory(
            at: stateFile.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? JSONEncoder().encode(kept).write(to: stateFile, options: .atomic)
    }

    // MARK: RemoteStore

    public func start(_ mirror: any RemoteStoreDelegate, fresh: Bool) async throws {
        self.mirror = mirror
        engine = nil
        askedForZones = false
        isTold = false
        kept = fresh ? Kept() : Self.read(stateFile)
        if fresh { keep() }
        engine = CKSyncEngine(
            CKSyncEngine.Configuration(
                database: container.privateCloudDatabase, stateSerialization: kept.engine, delegate: self))
        watchNetwork()
        await tellAccount()
    }

    public func stop() async {
        mirror = nil
        network?.cancel()
        network = nil
        let old = engine
        engine = nil
        await old?.cancelOperations()
    }

    public func send(saves: [String], deletes: [String]) async {
        guard let engine else { return }
        if !kept.hasZones, !askedForZones {
            askedForZones = true
            engine.state.add(pendingDatabaseChanges: [Self.main, Self.big].map { .saveZone(CKRecordZone(zoneID: $0)) })
        }
        let changes: [CKSyncEngine.PendingRecordZoneChange] =
            saves.map { .saveRecord(Self.contentID($0)) }
            + deletes.map { .deleteRecord(CKRecord.ID(recordName: $0, zoneID: Self.main)) }
        engine.state.add(pendingRecordZoneChanges: changes)
    }

    public func fetch(_ path: String) async throws -> URL? {
        do {
            let record = try await container.privateCloudDatabase.record(for: Self.contentID(path))
            return try Self.copy(of: record)
        } catch let error as CKError where error.code == .unknownItem {
            return nil
        } catch let error as CKError {
            throw RemoteFailure.later(error.retryAfterSeconds)
        }
    }

    public func syncNow() async {
        guard let engine else { return }
        do {
            try await engine.fetchChanges()
            try await engine.sendChanges()
            await works()
        } catch let error as CKError {
            if case .automatic(let condition?) = Self.meaning(of: error) {
                await mirror?.handle(.condition(condition))
            }
        } catch {
            // Cancelled. What waits is still noted.
        }
    }

    // MARK: CKSyncEngineDelegate

    public func handleEvent(_ event: CKSyncEngine.Event, syncEngine: CKSyncEngine) async {
        guard syncEngine === engine else { return }
        switch event {
        case .stateUpdate(let update):
            kept.engine = update.stateSerialization
            keep()
        case .accountChange(let change):
            askedForZones = false
            switch change.changeType {
            case .signIn(let user):
                await signedIn(user)
            case .switchAccounts(_, let user):
                kept.hasZones = false
                keep()
                await signedIn(user)
            case .signOut:
                isSignedOut = true
                await mirror?.handle(.condition(.noAccount))
            @unknown default:
                await tellAccount()
            }
        case .fetchedDatabaseChanges(let changes):
            await works()
            let ours = [Self.main, Self.big]
            if kept.hasZones, changes.deletions.contains(where: { ours.contains($0.zoneID) }) {
                await erased()
            } else if changes.modifications.contains(where: { $0.zoneID == Self.main }) {
                kept.hasZones = true
                keep()
            }
        case .fetchedRecordZoneChanges(let changes):
            let records = changes.modifications.map(\.record).filter { $0.recordID.zoneID == Self.main }
            await mirror?.handle(.arrived(records.map(Self.file)))
            let gone = changes.deletions.map(\.recordID).filter { $0.zoneID == Self.main }
            if !gone.isEmpty { await mirror?.handle(.removed(gone.map(\.recordName))) }
        case .willFetchChanges:
            fetchFailed = false
        case .didFetchRecordZoneChanges(let done):
            if done.error != nil { fetchFailed = true }
        case .didFetchChanges:
            if !fetchFailed { await mirror?.handle(.caughtUp) }
        case .sentDatabaseChanges(let sent):
            if sent.savedZones.contains(where: { $0.zoneID == Self.main }) {
                kept.hasZones = true
                keep()
            }
            // Asked for again with the next file.
            if !sent.failedZoneSaves.isEmpty { askedForZones = false }
        case .sentRecordZoneChanges(let sent):
            await handle(sent)
        case .willFetchRecordZoneChanges, .willSendChanges, .didSendChanges:
            break
        @unknown default:
            break
        }
    }

    public func nextRecordZoneChangeBatch(
        _ context: CKSyncEngine.SendChangesContext, syncEngine: CKSyncEngine
    ) async -> CKSyncEngine.RecordZoneChangeBatch? {
        guard syncEngine === engine else { return nil }
        let scope = context.options.scope
        let changes = syncEngine.state.pendingRecordZoneChanges.filter { scope.contains($0) }
        return await CKSyncEngine.RecordZoneChangeBatch(pendingChanges: changes) { id in
            if let record = await self.record(id) { return record }
            syncEngine.state.remove(pendingRecordZoneChanges: [.saveRecord(id)])
            return nil
        }
    }

    public func nextFetchChangesOptions(
        _ context: CKSyncEngine.FetchChangesContext, syncEngine: CKSyncEngine
    ) async -> CKSyncEngine.FetchChangesOptions {
        var options = context.options
        options.scope = .allExcluding([Self.big])
        return options
    }

    // MARK: What was sent

    private func record(_ id: CKRecord.ID) async -> CKRecord? {
        if id.zoneID == Self.main, Self.isBig(id.recordName) {
            let record = CKRecord(recordType: Self.type, recordID: id)
            record[Self.isBig] = 1
            return record
        }
        guard let out = await mirror?.outgoing(id.recordName) else { return nil }
        let record = out.tag.flatMap(Self.record(from:)) ?? CKRecord(recordType: Self.type, recordID: id)
        record[Self.content] = CKAsset(fileURL: out.content)
        return record
    }

    private func handle(_ sent: CKSyncEngine.Event.SentRecordZoneChanges) async {
        var saved: [(path: String, tag: Data?)] = []
        for record in sent.savedRecords {
            if record.recordID.zoneID == Self.big {
                announce(record.recordID.recordName)
            } else {
                saved.append((record.recordID.recordName, Self.tag(of: record)))
            }
        }
        if !sent.savedRecords.isEmpty { await works() }
        if !saved.isEmpty { await mirror?.handle(.saved(saved)) }
        for failed in sent.failedRecordSaves {
            let id = failed.record.recordID
            switch Self.meaning(of: failed.error) {
            case .automatic(let condition):
                if let condition { await mirror?.handle(.condition(condition)) }
            case .taken:
                await taken(id)
            case .noZone where kept.hasZones:
                return await erased()
            case .noZone:
                askedForZones = false
                await mirror?.handle(.failed(id.recordName, .later(5)))
            case .failure(let failure):
                await mirror?.handle(.failed(id.recordName, failure))
            }
        }
        var deleted = sent.deletedRecordIDs.map(\.recordName)
        for (id, error) in sent.failedRecordDeletes {
            switch Self.meaning(of: error) {
            case .automatic: break
            case .noZone where kept.hasZones: return await erased()
            case .failure(.gone): deleted.append(id.recordName)
            case .failure(let failure): await mirror?.handle(.failed(id.recordName, failure))
            case .taken, .noZone: await mirror?.handle(.failed(id.recordName, .later(nil)))
            }
        }
        if !deleted.isEmpty { await mirror?.handle(.deleted(deleted)) }
    }

    /// The bytes of a big file are there: now the others may know.
    private func announce(_ path: String) {
        let id = CKRecord.ID(recordName: path, zoneID: Self.main)
        engine?.state.add(pendingRecordZoneChanges: [.saveRecord(id)])
    }

    private func taken(_ id: CKRecord.ID) async {
        let path = id.recordName
        // The name of a big file says what is in it, so what is there is the same.
        if id.zoneID == Self.big { return announce(path) }
        if Self.isBig(path) { return await mirror?.handle(.saved([(path, nil)])) ?? () }
        do {
            // The record in the error comes without its asset.
            let record = try await container.privateCloudDatabase.record(for: id)
            await mirror?.handle(.taken(Self.file(record)))
        } catch {
            await mirror?.handle(.failed(path, .later((error as? CKError)?.retryAfterSeconds ?? 30)))
        }
    }

    private func erased() async {
        // The mirror notes it first: stopped in between, this device hears of it again.
        await mirror?.handle(.erased)
        kept.hasZones = false
        askedForZones = false
        keep()
    }

    // MARK: Account and network

    private func signedIn(_ user: CKRecord.ID) async {
        isSignedOut = false
        isTold = true
        await mirror?.handle(.account(Self.name(of: user)))
    }

    private func tellAccount() async {
        switch try? await container.accountStatus() {
        case .available:
            // With no network this may fail: the engine tells of a change before it syncs.
            if let user = try? await container.userRecordID() { await signedIn(user) }
        case .noAccount, .restricted:
            isSignedOut = true
            await mirror?.handle(.condition(.noAccount))
        default:
            break
        }
    }

    private func watchNetwork() {
        network?.cancel()
        let monitor = NWPathMonitor()
        monitor.pathUpdateHandler = { [weak self] path in
            let isUp = path.status == .satisfied
            Task { await self?.network(isUp) }
        }
        monitor.start(queue: .global(qos: .utility))
        network = monitor
    }

    /// iCloud answered.
    private func works() async {
        if !isTold { await tellAccount() }
        if !isSignedOut { await mirror?.handle(.condition(.working)) }
    }

    private func network(_ isUp: Bool) async {
        guard !isSignedOut else { return }
        await mirror?.handle(.condition(isUp ? .working : .offline))
        if isUp, !isTold { await tellAccount() }
    }

    // MARK: Records

    static func isBig(_ path: String) -> Bool { MirrorPath(path)?.isBlob == true }

    /// The record with the bytes of a file.
    static func contentID(_ path: String) -> CKRecord.ID {
        CKRecord.ID(recordName: path, zoneID: isBig(path) ? big : main)
    }

    /// The account, by a name that is of no use to anyone who reads the journal.
    static func name(of user: CKRecord.ID) -> String {
        SHA256.hash(data: Data(user.recordName.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    static func file(_ record: CKRecord) -> RemoteFile {
        RemoteFile(path: record.recordID.recordName, content: try? copy(of: record), tag: tag(of: record))
    }

    /// The file of an asset is of the system, which removes it when it wants.
    private static func copy(of record: CKRecord) throws -> URL? {
        guard let file = (record[content] as? CKAsset)?.fileURL else { return nil }
        let copy = FileManager.default.temporaryDirectory.appending(path: "knode-\(UUID().uuidString)")
        try FileManager.default.copyItem(at: file, to: copy)
        return copy
    }

    static func tag(of record: CKRecord) -> Data {
        let coder = NSKeyedArchiver(requiringSecureCoding: true)
        record.encodeSystemFields(with: coder)
        return coder.encodedData
    }

    static func record(from tag: Data) -> CKRecord? {
        guard let coder = try? NSKeyedUnarchiver(forReadingFrom: tag) else { return nil }
        coder.requiresSecureCoding = true
        defer { coder.finishDecoding() }
        return CKRecord(coder: coder)
    }

    enum Meaning: Equatable {
        /// The engine keeps the change and tries again by itself, as its documentation says.
        case automatic(RemoteCondition?)
        case taken
        case noZone
        case failure(RemoteFailure)
    }

    static func meaning(of error: CKError) -> Meaning {
        switch error.code {
        case .networkFailure, .networkUnavailable:
            .automatic(.offline)
        case .notAuthenticated:
            .automatic(.noAccount)
        case .accountTemporarilyUnavailable, .requestRateLimited, .serviceUnavailable, .zoneBusy:
            .automatic(nil)
        case .serverRecordChanged:
            .taken
        case .zoneNotFound, .userDeletedZone:
            .noZone
        case .unknownItem:
            .failure(.gone)
        case .quotaExceeded:
            .failure(.quota)
        case .batchRequestFailed, .partialFailure, .limitExceeded, .operationCancelled, .serverResponseLost,
            .internalError, .assetFileNotFound, .assetFileModified, .assetNotAvailable:
            .failure(.later(error.retryAfterSeconds ?? 30))
        default:
            .failure(.refused(error.localizedDescription))
        }
    }
}
