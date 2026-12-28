import Foundation
import KnodeCloudMirror
import KnodeCloudMirrorTesting
import KnodeCore
import Synchronization
@testable import Knode

/// A server that answers what a test says, instead of the core.
final class FakeSync: KnodeSyncProtocol, Sendable {
    struct State {
        var calls: [String] = []
        var fails: [String: KnodeError] = [:]
        var report = FakeSync.report()
        var spaces: [CarriedSpace] = []
        var people: [TeamPerson] = []
        var invites: [TeamInvite] = []
        var links: [NoteLink] = []
        var storage: CloudStorage?
        var devices: [SyncDevice] = []
        var authors: [ChangeAuthor] = []
        var hasAccount = false
        var hasFile = true
        var hasChanges = false
        var news = 0
        /// Links that `stopSharing` does not find.
        var missing: Set<String> = []
        /// A round that lasts until sync is paused.
        var isSlow = false
        var isPaused = false
        var progress: SyncProgress?
        var name = "Ada"
    }

    let state = Mutex(State())
    var calls: [String] { state.withLock(\.calls) }
    func set(_ change: (inout State) -> Void) { state.withLock { change(&$0) } }

    static func report(
        changed: Bool = false, waiting: UInt64 = 0, missing: UInt64 = 0, missingFiles: UInt64 = 0, refused: [String] = [], role: String = "owner",
        keptHere: UInt64 = 0, peopleWaiting: UInt64 = 0, keptNotes: [KeptNote] = [], keysMissing: [MissingSpaceKey] = []
    ) -> SyncReport {
        SyncReport(
            sent: 0, received: 0, filesSent: 0, waiting: waiting, missing: missing, missingFiles: missingFiles, changed: changed, refused: refused, role: role,
            keptHere: keptHere, teamChanged: false, peopleWaiting: peopleWaiting, keptNotes: keptNotes, snapshotRefused: nil, leftOut: 0, keysMissing: keysMissing
        )
    }

    @discardableResult
    private func did(_ call: String, _ detail: String = "") throws -> State {
        try state.withLock { state in
            state.calls.append(detail.isEmpty ? call : "\(call) \(detail)")
            if state.isPaused { throw KnodeError.SyncOffline(message: "paused") }
            if let error = state.fails[call] { throw error }
            return state
        }
    }

    static let invited = TeamInvited(space: "S", role: "editor", account: "ada", name: "Ada", expiresAt: 4_000_000_000)

    func acceptInvite(link: String) throws -> TeamInvited {
        try did("accept")
        set { $0.spaces.append(CarriedSpace(id: "S", name: "", role: "", waiting: true, refused: false)) }
        return Self.invited
    }
    func account() -> String { "me" }
    func code() -> String { "abcd-efgh-ijkl-mnop" }
    func add(space: KnodeSpace) throws { try did("add") }
    func authors(space: KnodeSpace, changes: [Int64]) throws -> [ChangeAuthor] { try did("authors").authors.filter { changes.contains($0.change) } }
    func bring(id: String, path: String) throws -> KnodeSpace {
        let name = try did("bring", id).spaces.first { $0.id == id }?.name ?? ""
        return try KnodeSpace.create(path: path, name: name)
    }
    func cancelInvite(space: KnodeSpace, id: String) throws { try did("cancelInvite", id) }
    func changeKey(space: KnodeSpace) throws { try did("changeKey") }
    func deleteAccount() throws { try did("deleteAccount") }
    func deleteAccountWith(spaces: [KnodeSpace], anyway: Bool) throws { try did(anyway ? "deleteAccountAnyway" : "deleteAccount", "\(spaces.count)") }
    func deleteSpaceAnyway(space: KnodeSpace, name: String) throws { try did("deleteSpaceAnyway", name) }
    func deleteSpace(space: KnodeSpace, name: String) throws { try did("deleteSpace", name) }
    func devices() throws -> [SyncDevice] { try did("devices").devices }
    func fetchFile(space: KnodeSpace, hash: String) throws -> Bool { try did("fetchFile").hasFile }
    func hasChanges(space: KnodeSpace) throws -> Bool { state.withLock(\.hasChanges) }
    func invite(space: KnodeSpace, role: String, expiresIn: Int64?) throws -> NewTeamInvite {
        try did("invite", role)
        return NewTeamInvite(link: "https://notes.example.com/i/abc#root.secret", invite: TeamInvite(id: "i1", role: role, createdBy: "me", expiresAt: 4_000_000_000), first: true)
    }
    func invites(space: KnodeSpace) throws -> [TeamInvite] { try did("invites").invites }
    func isOn(space: KnodeSpace) throws -> Bool { true }
    func keptNotesSeen(space: KnodeSpace, ids: [String]) throws { try did("keptNotesSeen"); state.withLock { $0.report.keptNotes.removeAll { ids.contains($0.id) } } }
    func leave(space: KnodeSpace) throws { try did("leave") }
    func letIn(space: KnodeSpace, account: String, role: String) throws { try did("letIn", "\(account) \(role)") }
    func listen(seconds: UInt32) throws -> Bool {
        let news = try state.withLock { state in
            if let error = state.fails["listen"] { throw error }
            defer { state.news = max(0, state.news - 1) }
            return state.news > 0
        }
        if !news { Thread.sleep(forTimeInterval: 0.05) }
        return news
    }
    func lookAtInvite(link: String) throws -> TeamInvited { try did("look"); return Self.invited }
    func missingFiles(space: KnodeSpace) throws -> [String] { [] }
    func myName() throws -> String {
        let state = try did("myName")
        guard state.hasAccount else { throw KnodeError.Sync(code: "unknown_account", message: "no account") }
        return state.name
    }
    func passOwnership(space: KnodeSpace, account: String) throws { try did("passOwnership", account) }
    func progress(space: String) -> SyncProgress? { state.withLock(\.progress) }
    func pause(paused: Bool) { set { $0.isPaused = paused } }
    func people(space: KnodeSpace) throws -> [TeamPerson] { try did("people").people }
    func refuse(space: KnodeSpace, account: String) throws { try did("refuse", account) }
    func register(name: String, invite: String?) throws {
        try did("register", "\(name) \(invite ?? "-")")
        set { $0.hasAccount = true }
    }
    func remove(space: KnodeSpace) throws { try did("remove") }
    func removePerson(space: KnodeSpace, account: String) throws { try did("removePerson", account) }
    func renameDevice(device: String, name: String) throws { try did("renameDevice", "\(device) \(name)") }
    func renameMe(name: String) throws { try did("renameMe", name) }
    func setRole(space: KnodeSpace, account: String, role: String) throws { try did("setRole", "\(account) \(role)") }
    func shareNote(space: KnodeSpace, note: String, expiresIn: Int64?) throws -> NewNoteLink {
        try did("share")
        return NewNoteLink(id: "l1", link: "https://notes.example.com/s/l1#key", shown: [note])
    }
    func previewSpaceLink(space: KnodeSpace, project: String?, everything: Bool) throws -> SpaceLinkContents {
        try did("preview", "\(project ?? "all") \(everything)")
        return SpaceLinkContents(name: "Garden", notes: everything ? 5 : 3, documents: everything ? 1 : 0, documentTitles: everything ? ["Bank statement"] : [],
                                 others: everything ? 1 : 0, leftOut: everything ? 0 : 2, tooLarge: false, tooLong: nil, digest: "d3")
    }
    func shareSpace(space: KnodeSpace, project: String?, everything: Bool, digest: String, expiresIn: Int64?) throws -> NewNoteLink {
        try did("shareSpace", "\(project ?? "all") \(everything) \(digest) \(expiresIn ?? 0)")
        return NewNoteLink(id: "l2", link: "https://notes.example.com/s/l2#key", shown: try space.recent(limit: 10).map(\.id))
    }
    func cloudStorage(space: KnodeSpace) throws -> CloudStorage? { try did("cloudStorage").storage }
    func sharedNotes() throws -> [NoteLink] { try did("links").links }
    func signOut(device: String) throws { try did("signOut", device) }
    func spaces() throws -> [CarriedSpace] { try did("spaces").spaces }
    func stopSharing(id: String) throws {
        if try did("stopSharing", id).missing.contains(id) { throw KnodeError.Sync(code: "not_found", message: "") }
        state.withLock { $0.links.removeAll { $0.id == id } }
    }
    func sync(space: KnodeSpace) throws -> SyncReport {
        while try did("sync").isSlow { Thread.sleep(forTimeInterval: 0.02) }
        return state.withLock(\.report)
    }
    func tryRefusedAgain(space: KnodeSpace) throws -> Bool { try did("tryRefusedAgain"); return true }
}

/// Secrets in memory, so the tests leave nothing in a Keychain.
final class MemorySecrets: SecretStore, SharedPhrase {
    private let kept = Mutex<[String: String]>([:])
    init(_ phrase: String? = nil) { if let phrase { kept.withLock { $0["phrase"] = phrase } } }
    func read(_ name: String) throws -> String? { kept.withLock { $0[name] } }
    func write(_ value: String, as name: String) throws { kept.withLock { $0[name] = value } }
    func remove(_ name: String) throws { kept.withLock { $0[name] = nil } }
    func phrase() throws -> String? { try read("phrase") }
    func save(_ phrase: String) throws {
        if let there = try read("phrase"), there != phrase { throw PhraseKeychain.Failure.another }
        try write(phrase, as: "phrase")
    }
    var names: Set<String> { Set(kept.withLock { $0.keys }) }
}

/// What iOS gives for a download that goes on, as a test says.
@MainActor
final class FakeContinuedWork: ContinuedWork {
    var isGranted = false
    var told: [Double] = []
    var finished: Bool?
    var stopped: (@MainActor () async -> Void)?
    nonisolated init() {}
    /// Whether iOS says yes at once, or when the test does.
    var isQuick = true
    private var mayStart: (@MainActor () -> Bool)?
    func begin(title: String, mayStart: @escaping @MainActor () -> Bool, stopped: @escaping @MainActor () async -> Void) {
        (self.mayStart, self.stopped) = (mayStart, stopped)
        if isQuick { grant() }
    }
    func grant() { isGranted = mayStart?() == true }
    func tell(_ step: ContinuedStep) { told.append(step.fraction) }
    func finish(_ success: Bool) { finished = success; isGranted = false }
    func expire() async { isGranted = false; await stopped?() }
}

extension SyncServices {
    static func fake(_ fake: FakeSync, secrets: MemorySecrets = MemorySecrets()) -> SyncServices {
        SyncServices(secrets: secrets, server: { _, _, url, _, _ in
            if url.contains(" ") { throw KnodeError.Sync(code: "bad_address", message: "bad") }
            return fake
        })
    }

    /// The real core over an iCloud in memory.
    static func iCloud(_ cloud: MemoryCloud, store: MemoryStore? = nil, secrets: MemorySecrets = MemorySecrets(), shared: MemorySecrets) -> SyncServices {
        SyncServices(secrets: secrets, sharedPhrase: shared, mirror: { folder, state in
            CloudMirror(folder: folder, state: state, store: store ?? MemoryStore(cloud))
        })
    }
}
