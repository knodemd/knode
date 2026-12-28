import Foundation

/// Sync and other people, through Knode Service (`PROTOCOL.md`, "Sync" and "Other people"). The
/// service does the rounds and keeps the recovery phrase; the app shows how it goes and asks.
/// Every call may wait for a server.
protocol SyncClient: Sendable {
    func status() async throws -> SyncStatus
    /// Adds a carrier for a person who is new to it.
    func setUp(_ carrier: CarrierPlace, name: String?, invite: String?) async throws -> SyncSetUp
    /// Adds a carrier that knows the person. Without `phrase`, with the one of this device.
    func join(_ carrier: CarrierPlace, phrase: String?) async throws -> SyncStatus
    func phrase() async throws -> String
    func spaces(of carrier: String) async throws -> [CarriedSpace]
    func add(_ space: URL, to carrier: String) async throws -> SyncStatus
    func bring(_ id: String, from carrier: String, to space: URL) async throws -> SyncStatus
    func remove(_ space: URL) async throws -> SyncStatus
    func syncNow() async throws -> SyncStatus
    func keptSeen(_ notes: [Node.ID], in space: URL) async throws -> SyncStatus
    /// Asks for a file that stayed behind. True once it is here.
    func fetch(_ hash: String, in space: URL) async throws -> Bool
    func removeCarrier(_ id: String) async throws -> SyncStatus
    func stop() async throws -> SyncStatus
    /// Both are refused while something is only there, unless `anyway`.
    func deleteSpace(_ space: URL, name: String, anyway: Bool) async throws -> SyncStatus
    func deleteAccount(_ carrier: String, anyway: Bool) async throws -> SyncStatus
    func devices(of carrier: String) async throws -> [SyncDevice]
    func signOut(_ device: String, of carrier: String) async throws -> [SyncDevice]
    /// The name others see, after changing it when there is a new one.
    func name(_ new: String?, in carrier: String) async throws -> String

    func people(in space: URL) async throws -> Team
    func invite(to space: URL, role: SyncRole, seconds: Int64) async throws -> NewInvite
    func invites(to space: URL) async throws -> [TeamInvite]
    func cancelInvite(_ id: String, to space: URL) async throws -> [TeamInvite]
    func look(at link: String) async throws -> InviteLook
    func accept(_ link: String, name: String?) async throws -> InviteAccepted
    func letIn(_ account: String, to space: URL, role: SyncRole) async throws -> Team
    func refuse(_ account: String, in space: URL) async throws -> Team
    func setRole(_ role: SyncRole, of account: String, in space: URL) async throws -> Team
    func removePerson(_ account: String, from space: URL) async throws -> Team
    func changeKey(of space: URL) async throws -> Team
    func leave(_ space: URL) async throws -> SyncStatus
    func passOwnership(of space: URL, to account: String) async throws -> Team
    func authors(of changes: [Int64], in space: URL) async throws -> [ChangeAuthor]

    func share(_ note: Node.ID, in space: URL, seconds: Int64?, through carrier: String) async throws -> NewNoteLink
    func previewLink(to space: URL, project: Node.ID?, everything: Bool) async throws -> SpaceLinkContents
    func share(_ space: URL, project: Node.ID?, everything: Bool, digest: String, seconds: Int64?, through carrier: String) async throws -> NewNoteLink
    /// How much a space takes on its server; `nil` when it is on none, or it does not say.
    func cloudStorage(of space: URL) async throws -> CloudStorage?
    /// The links this Mac made that show a note, asking no server.
    func links(showing note: Node.ID, in space: URL) async throws -> [SharedNote]
    func sharedNotes(of carrier: String) async throws -> [SharedNote]
    func stopSharing(_ id: String, of carrier: String) async throws -> [SharedNote]
}

/// What can carry the changes of a space to other devices.
enum CarrierPlace: Hashable, Sendable {
    case folder(URL)
    case server(String)

    var json: JSONValue {
        switch self {
        case .folder(let url): ["kind": "folder", "path": .string(ServiceSpaceStore.path(of: url))]
        case .server(let address): ["kind": "cloud", "url": .string(address)]
        }
    }
}

/// What a person may do in a space.
enum SyncRole: String, CaseIterable, Hashable, Sendable, Codable {
    case owner, admin, editor, reader
}

/// `sync.status`.
struct SyncStatus: Hashable, Sendable, Decodable {
    var account: String?
    /// What others compare to know this person.
    var code: String?
    var error: String?
    var carriers: [SyncCarrier] = []
    var spaces: [SyncedSpace] = []
    /// Whether nothing syncs and the recovery phrase is still on this Mac.
    var phraseKept: Bool?
    /// After stopping: how many links made on this Mac go on working, and can't be ended from it.
    var linksLeft: Int?
}

struct SyncCarrier: Hashable, Sendable, Decodable, Identifiable {
    var id: String
    var kind: String
    var path: String?
    var url: String?
    var account: String = ""
    var device: String = ""
    var error: String?
    var errorKind: String?
    /// How many links made on this Mac work there.
    var links: Int?

    var isServer: Bool { kind == "cloud" }
}

/// A space of this Mac that syncs.
struct SyncedSpace: Hashable, Sendable, Decodable {
    struct MissingKey: Hashable, Sendable, Decodable {
        var epoch: Int
        var madeBy: String
        var name: String?
    }

    struct KeptNote: Hashable, Sendable, Decodable, Identifiable {
        var id: String
        var title: String
    }

    var id: String
    /// Where it is on this Mac.
    var space: String
    var carrier: String
    var state: String
    var error: String?
    var errorKind: String?
    var role: String?
    var syncedAt: Int64?
    var toSend: Int?
    var waiting: Int?
    var missing: Int?
    /// Changes of this Mac that the carrier lost, and that go again in a while.
    var lost: Int?
    var missingFiles: Int?
    var refused: [String]?
    var peopleWaiting: Int?
    var keptHere: Int?
    var keptNotes: [KeptNote]?
    var leftOut: Int?
    var snapshotRefused: String?
    var keysMissing: [MissingKey]?

    var url: URL { URL(filePath: space, directoryHint: .isDirectory) }
    var person: SyncRole? { role.flatMap(SyncRole.init) }
    /// The space is over for this person: deleted by an owner, or they were taken out.
    var isGone: Bool { state == "gone" }
}

/// `sync.set_up`: the phrase only the first time.
struct SyncSetUp: Sendable, Decodable {
    var phrase: String?
    var status: SyncStatus
}

/// A space as a carrier has it: an item of `sync.spaces`.
struct CarriedSpace: Hashable, Sendable, Decodable, Identifiable {
    var id: String
    var carrier: String
    var name: String = ""
    var role: String?
    /// Accepted, and nobody has let the person in yet.
    var waiting: Bool?
    /// They were told no.
    var refused: Bool?
    var error: String?
    /// Where it is on this Mac, when it syncs here.
    var space: String?

    /// Whether it can be brought to this Mac now.
    var canBring: Bool { space == nil && waiting != true && refused != true && error == nil }
    /// Someone else shares it with the person, or it waits for their yes.
    var isOfOthers: Bool { waiting == true || refused == true || role.map { $0 != SyncRole.owner.rawValue } == true }
}

struct SyncDevice: Hashable, Sendable, Decodable, Identifiable {
    var id: String
    var name: String
    /// In seconds since 1970, as the rest of times of a server.
    var createdAt: Int64
    var lastSeenAt: Int64?
    var current: Bool
}

/// `team.people`.
struct Team: Hashable, Sendable, Decodable {
    var id: String
    var role: String
    var people: [TeamPerson]

    var mine: SyncRole { SyncRole(rawValue: role) ?? .reader }
}

struct TeamPerson: Hashable, Sendable, Decodable, Identifiable {
    var account: String
    /// As the server says it: two may be the same, and empty is not known yet.
    var name: String = ""
    /// What tells who they are, whatever the server says.
    var code: String = ""
    /// How this Mac knew the account before.
    var knownAs: String?
    var role: String?
    var waiting: Bool = false
    var you: Bool = false

    var id: String { account }
    var person: SyncRole? { role.flatMap(SyncRole.init) }
    /// What to call them: their name, or their code while it is not known.
    var title: String { name.isEmpty ? code : name }
}

struct TeamInvite: Hashable, Sendable, Decodable, Identifiable {
    var id: String
    var role: String
    var createdBy: String
    var expiresAt: Int64
}

/// `team.invite`. The link is not kept anywhere, so it is shown once.
struct NewInvite: Hashable, Sendable, Decodable {
    var link: String
    var invite: TeamInvite
    /// `off`, `stopped` or `on`: whether conversations of agents go into the space.
    var capture: String?
    var pausedSources: [String]?
}

struct Invited: Hashable, Sendable, Decodable {
    var space: String
    var role: String
    var account: String
    var name: String
    var expiresAt: Int64
}

struct InviteLook: Hashable, Sendable, Decodable {
    var server: String
    /// Missing when this Mac does not use that server yet.
    var invited: Invited?
}

struct InviteAccepted: Sendable, Decodable {
    var invited: Invited
    var phrase: String?
}

/// Who signed a change that came from a shared space.
struct ChangeAuthor: Hashable, Sendable, Decodable {
    var change: Int64
    var account: String
    var name: String
    var you: Bool
}

struct NewNoteLink: Hashable, Sendable, Decodable {
    var id: String
    var link: String
}

struct SharedNote: Hashable, Sendable, Decodable, Identifiable {
    var id: String
    var carrier: String
    /// `note`, `space` or `project`. Only the device that made the link knows this and the rest.
    var shows: String?
    var title: String?
    var space: String?
    var node: String?
    /// Something it shows is not here any more, and the link still shows it.
    var deleted: Bool?
    /// `ending` or `ended`, when a note it shows was erased for good.
    var over: String?
    var createdAt: Int64
    var expiresAt: Int64?
    /// Why the server could not be asked: then this is what the Mac knows.
    var unchecked: String?
}

/// What the link of a space shows, or would show: `share.preview`.
struct SpaceLinkContents: Hashable, Sendable, Decodable {
    var name: String
    var notes: Int
    /// How many of them are imported documents, and the titles of the first.
    var documents: Int
    var documentTitles: [String]
    /// How many of them are conversations, messages and other things nobody wrote as a note.
    var others: Int
    var leftOut: Int
    var tooLarge: Bool
    /// The title of a note too long for a link. None is made then.
    var tooLong: String?
    /// What stands for all of it, with the text: a link is made only of this.
    var digest: String
}

/// Sync through Knode Service. Each call has a connection of its own: one that waits for a slow
/// server keeps no other waiting.
struct ServiceSync: SyncClient {
    var socketURL: URL = KnodeHome.current.socketURL

    func status() async throws -> SyncStatus { try await call("sync.status") }

    func setUp(_ carrier: CarrierPlace, name: String?, invite: String?) async throws -> SyncSetUp {
        try await call("sync.set_up", ["carrier": carrier.json, "name": .text(name), "invite": .text(invite)])
    }

    func join(_ carrier: CarrierPlace, phrase: String?) async throws -> SyncStatus {
        try await call("sync.join", ["carrier": carrier.json, "phrase": .text(phrase)])
    }

    func phrase() async throws -> String { try await call("sync.phrase") }

    func spaces(of carrier: String) async throws -> [CarriedSpace] { try await call("sync.spaces", ["carrier": .string(carrier)]) }

    func add(_ space: URL, to carrier: String) async throws -> SyncStatus {
        try await call("sync.add", ["space": .path(space), "carrier": .string(carrier)])
    }

    func bring(_ id: String, from carrier: String, to space: URL) async throws -> SyncStatus {
        try await call("sync.bring", ["id": .string(id), "space": .path(space), "carrier": .string(carrier)])
    }

    func remove(_ space: URL) async throws -> SyncStatus { try await call("sync.remove", ["space": .path(space)]) }

    func syncNow() async throws -> SyncStatus { try await call("sync.now") }

    func keptSeen(_ notes: [Node.ID], in space: URL) async throws -> SyncStatus {
        try await call("sync.kept_seen", ["space": .path(space), "ids": .array(notes.map(JSONValue.string))])
    }

    func fetch(_ hash: String, in space: URL) async throws -> Bool {
        try await call("sync.fetch", ["space": .path(space), "hash": .string(hash)])
    }

    func removeCarrier(_ id: String) async throws -> SyncStatus { try await call("sync.remove_carrier", ["id": .string(id)]) }

    func stop() async throws -> SyncStatus { try await call("sync.stop") }

    func deleteSpace(_ space: URL, name: String, anyway: Bool) async throws -> SyncStatus {
        try await call("sync.delete_space", ["space": .path(space), "name": .string(name), "anyway": .bool(anyway)])
    }

    func deleteAccount(_ carrier: String, anyway: Bool) async throws -> SyncStatus {
        try await call("sync.delete_account", ["carrier": .string(carrier), "anyway": .bool(anyway)])
    }

    func devices(of carrier: String) async throws -> [SyncDevice] { try await call("sync.devices", ["carrier": .string(carrier)]) }

    func signOut(_ device: String, of carrier: String) async throws -> [SyncDevice] {
        try await call("sync.sign_out", ["id": .string(device), "carrier": .string(carrier)])
    }

    func name(_ new: String?, in carrier: String) async throws -> String {
        try await call("sync.name", ["name": .text(new), "carrier": .string(carrier)])
    }

    func people(in space: URL) async throws -> Team { try await call("team.people", ["space": .path(space)]) }

    func invite(to space: URL, role: SyncRole, seconds: Int64) async throws -> NewInvite {
        try await call("team.invite", ["space": .path(space), "role": .string(role.rawValue), "expires_in": .int(seconds)])
    }

    func invites(to space: URL) async throws -> [TeamInvite] { try await call("team.invites", ["space": .path(space)]) }

    func cancelInvite(_ id: String, to space: URL) async throws -> [TeamInvite] {
        try await call("team.cancel_invite", ["space": .path(space), "id": .string(id)])
    }

    func look(at link: String) async throws -> InviteLook { try await call("team.look", ["link": .string(link)]) }

    func accept(_ link: String, name: String?) async throws -> InviteAccepted {
        try await call("team.accept", ["link": .string(link), "name": .text(name)])
    }

    func letIn(_ account: String, to space: URL, role: SyncRole) async throws -> Team {
        try await call("team.let_in", ["space": .path(space), "account": .string(account), "role": .string(role.rawValue)])
    }

    func refuse(_ account: String, in space: URL) async throws -> Team {
        try await call("team.refuse", ["space": .path(space), "account": .string(account)])
    }

    func setRole(_ role: SyncRole, of account: String, in space: URL) async throws -> Team {
        try await call("team.set_role", ["space": .path(space), "account": .string(account), "role": .string(role.rawValue)])
    }

    func removePerson(_ account: String, from space: URL) async throws -> Team {
        try await call("team.remove", ["space": .path(space), "account": .string(account)])
    }

    func changeKey(of space: URL) async throws -> Team { try await call("team.change_key", ["space": .path(space)]) }

    func leave(_ space: URL) async throws -> SyncStatus { try await call("team.leave", ["space": .path(space)]) }

    func passOwnership(of space: URL, to account: String) async throws -> Team {
        try await call("team.pass_ownership", ["space": .path(space), "account": .string(account)])
    }

    func authors(of changes: [Int64], in space: URL) async throws -> [ChangeAuthor] {
        try await call("team.authors", ["space": .path(space), "changes": .array(changes.map { .int($0) })])
    }

    func share(_ note: Node.ID, in space: URL, seconds: Int64?, through carrier: String) async throws -> NewNoteLink {
        try await call("share.create", ["space": .path(space), "id": .string(note), "expires_in": seconds.map { .int($0) } ?? .null, "carrier": .string(carrier)])
    }

    func previewLink(to space: URL, project: Node.ID?, everything: Bool) async throws -> SpaceLinkContents {
        try await call("share.preview", ["space": .path(space), "project": .text(project), "everything": .bool(everything)])
    }

    func share(_ space: URL, project: Node.ID?, everything: Bool, digest: String, seconds: Int64?, through carrier: String) async throws -> NewNoteLink {
        try await call("share.create_space", ["space": .path(space), "project": .text(project), "everything": .bool(everything), "digest": .string(digest),
                                              "expires_in": seconds.map { .int($0) } ?? .null, "carrier": .string(carrier)])
    }

    func cloudStorage(of space: URL) async throws -> CloudStorage? { try await call("storage.cloud", ["space": .path(space)]) }

    func links(showing note: Node.ID, in space: URL) async throws -> [SharedNote] {
        try await call("share.showing", ["space": .path(space), "id": .string(note)])
    }

    func sharedNotes(of carrier: String) async throws -> [SharedNote] { try await call("share.list", ["carrier": .string(carrier)]) }

    func stopSharing(_ id: String, of carrier: String) async throws -> [SharedNote] {
        try await call("share.revoke", ["id": .string(id), "carrier": .string(carrier)])
    }

    /// Params that are `null` are left out: the service takes a missing one as not given.
    private func call<Result: Decodable & Sendable>(_ method: String, _ params: [String: JSONValue] = [:]) async throws -> Result {
        let connection = try ServiceConnection.connect(to: socketURL)
        defer { connection.close() }
        return try await connection.call(method, params.filter { $0.value != .null }, as: Result.self)
    }
}

extension JSONValue {
    fileprivate static func path(_ url: URL) -> JSONValue { .string(ServiceSpaceStore.path(of: url)) }
    fileprivate static func text(_ text: String?) -> JSONValue { text.map { .string($0) } ?? .null }
}
