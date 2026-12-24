import Foundation
import KnodeCloudMirror
@testable import Knode

/// Sync without a service: it keeps what it was asked, and answers as Knode Service does.
@MainActor
final class FakeSync: SyncClient {
    var current = SyncStatus()
    var there: [String: [CarriedSpace]] = [:]
    var teams: [String: Team] = [:]
    var pending: [TeamInvite] = []
    var shared: [SharedNote] = []
    var storage: CloudStorage?
    var machines = [
        SyncDevice(id: "d1", name: "Mac", createdAt: 1_790_000_000, lastSeenAt: nil, current: true),
        SyncDevice(id: "d2", name: "iPhone", createdAt: 1_790_100_000, lastSeenAt: 1_790_200_000, current: false),
    ]
    var signers: [ChangeAuthor] = []
    /// Who signed every change, when it is one person.
    var signer: String?
    var looked = InviteLook(server: "https://knode.example.com", invited: nil)
    /// The phrase of this Mac, once it has one.
    var kept: String?
    /// The phrase made for a person who is new.
    var next = FakeSync.words
    var calls: [String] = []
    /// What the next call of a method fails with.
    var failures: [String: ServiceError] = [:]
    var stopped = false

    nonisolated static let words = Array(repeating: ["apple", "river", "stone", "cloud"], count: 6).flatMap { $0 }.joined(separator: " ")
    nonisolated static let other = Array(repeating: ["lemon", "north", "piano", "quiet"], count: 6).flatMap { $0 }.joined(separator: " ")

    static func failure(_ kind: String, _ message: String = "the core said no") -> ServiceError {
        .remote(code: -32040, kind: kind, message: message, later: [])
    }

    private func note(_ method: String, _ detail: String = "") throws {
        calls.append(detail.isEmpty ? method : "\(method) \(detail)")
        if stopped { throw ServiceError.unavailable("no") }
        if let failure = failures.removeValue(forKey: method) { throw failure }
    }

    func status() throws -> SyncStatus {
        if stopped { throw ServiceError.unavailable("no") }
        if let failure = failures.removeValue(forKey: "status") { throw failure }
        return current
    }

    private func added(_ place: CarrierPlace) -> SyncCarrier {
        let id = "c\(current.carriers.count + 1)"
        let carrier = switch place {
        case .folder(let url): SyncCarrier(id: id, kind: "folder", path: url.path(percentEncoded: false), account: "ada", device: "d1")
        case .server(let address): SyncCarrier(id: id, kind: "cloud", url: address, account: "ada", device: "d1")
        }
        current.carriers.append(carrier)
        current.account = "ada"
        current.phraseKept = nil
        current.code = "abcd-efgh-ijkl-mnop"
        return carrier
    }

    func setUp(_ carrier: CarrierPlace, name: String?, invite: String?) throws -> SyncSetUp {
        try note("set_up", [name, invite].compactMap { $0 }.joined(separator: " "))
        let made = current.carriers.isEmpty ? kept ?? next : nil
        _ = added(carrier)
        kept = kept ?? next
        return SyncSetUp(phrase: made, status: current)
    }

    func join(_ carrier: CarrierPlace, phrase: String?) throws -> SyncStatus {
        try note("join")
        if let phrase, let kept, phrase != kept { throw Self.failure(current.carriers.isEmpty ? "sync_phrase_kept" : "sync_other_phrase") }
        if let phrase { kept = phrase }
        _ = added(carrier)
        return current
    }

    func phrase() throws -> String {
        try note("phrase")
        return kept ?? ""
    }

    func spaces(of carrier: String) throws -> [CarriedSpace] {
        if let failure = failures["spaces \(carrier)"] { throw failure }
        return there[carrier] ?? []
    }

    func add(_ space: URL, to carrier: String) throws -> SyncStatus {
        try note("add", "\(space.lastPathComponent) \(carrier)")
        current.spaces.append(Self.synced(space, carrier: carrier))
        return current
    }

    func bring(_ id: String, from carrier: String, to space: URL) throws -> SyncStatus {
        try note("bring", "\(id) \(space.lastPathComponent)")
        current.spaces.append(Self.synced(space, carrier: carrier, state: "syncing"))
        if let index = there[carrier]?.firstIndex(where: { $0.id == id }) { there[carrier]?[index].space = space.path(percentEncoded: false) }
        return current
    }

    func remove(_ space: URL) throws -> SyncStatus {
        try note("remove", space.lastPathComponent)
        current.spaces.removeAll { SyncModel.same($0.space, space) }
        return current
    }

    func syncNow() throws -> SyncStatus { try note("now"); return current }
    func keptSeen(_ notes: [Node.ID], in space: URL) throws -> SyncStatus {
        try note("kept_seen", notes.joined(separator: ","))
        for index in current.spaces.indices { current.spaces[index].keptNotes?.removeAll { notes.contains($0.id) } }
        return current
    }

    func fetch(_ hash: String, in space: URL) throws -> Bool { try note("fetch", hash); return true }

    func removeCarrier(_ id: String) throws -> SyncStatus {
        try note("remove_carrier", id)
        let left = shared.filter { $0.carrier == id }.count
        defer { shared.removeAll { $0.carrier == id } }
        current.carriers.removeAll { $0.id == id }
        current.spaces.removeAll { $0.carrier == id }
        if current.carriers.isEmpty, kept != nil { current.phraseKept = true }
        var answer = current
        answer.linksLeft = left
        return answer
    }

    func stop() throws -> SyncStatus {
        try note("stop")
        current = SyncStatus()
        kept = nil
        return SyncStatus(linksLeft: shared.count)
    }

    func deleteSpace(_ space: URL, name: String, anyway: Bool) throws -> SyncStatus {
        try note("delete_space", anyway ? "\(name) anyway" : name)
        return current
    }

    func deleteAccount(_ carrier: String, anyway: Bool) throws -> SyncStatus {
        try note("delete_account", anyway ? "\(carrier) anyway" : carrier)
        return try removeCarrier(carrier)
    }

    func devices(of carrier: String) throws -> [SyncDevice] { machines }

    func signOut(_ device: String, of carrier: String) throws -> [SyncDevice] {
        try note("sign_out", device)
        machines.removeAll { $0.id == device }
        return machines
    }

    func name(_ new: String?, in carrier: String) throws -> String {
        if let new { try note("name", new) }
        return new ?? "Ada"
    }

    private func team(_ space: URL) throws -> Team {
        guard let team = teams[space.lastPathComponent] else { throw Self.failure("team_no_teams") }
        return team
    }

    private func change(_ space: URL, _ change: (inout Team) -> Void) throws -> Team {
        var team = try team(space)
        change(&team)
        teams[space.lastPathComponent] = team
        return team
    }

    func people(in space: URL) throws -> Team {
        if stopped { throw ServiceError.unavailable("no") }
        if let failure = failures.removeValue(forKey: "people") { throw failure }
        return try team(space)
    }

    func invite(to space: URL, role: SyncRole, seconds: Int64) throws -> NewInvite {
        try note("invite", "\(role.rawValue) \(seconds)")
        let invite = TeamInvite(id: "i\(pending.count + 1)", role: role.rawValue, createdBy: "ada", expiresAt: 1_797_000_000)
        pending.append(invite)
        return NewInvite(link: "https://knode.example.com/i/Zm9v#cm9vdA.c2VjcmV0", invite: invite, capture: "stopped", pausedSources: ["gmail"])
    }

    func invites(to space: URL) throws -> [TeamInvite] { pending }

    func cancelInvite(_ id: String, to space: URL) throws -> [TeamInvite] {
        try note("cancel_invite", id)
        pending.removeAll { $0.id == id }
        return pending
    }

    func look(at link: String) throws -> InviteLook { try note("look"); return looked }

    func accept(_ link: String, name: String?) throws -> InviteAccepted {
        try note("accept", name ?? "")
        let invited = looked.invited ?? Self.invited()
        let isNew = !current.carriers.contains(where: \.isServer)
        let id = isNew ? added(.server(looked.server)).id : current.carriers.first(where: \.isServer)!.id
        there[id, default: []].append(CarriedSpace(id: invited.space, carrier: id, waiting: true))
        let phrase = kept == nil ? next : nil
        kept = kept ?? next
        return InviteAccepted(invited: invited, phrase: phrase)
    }

    func letIn(_ account: String, to space: URL, role: SyncRole) throws -> Team {
        try note("let_in", "\(account) \(role.rawValue)")
        return try set(role, of: account, in: space)
    }

    private func set(_ role: SyncRole, of account: String, in space: URL) throws -> Team {
        try change(space) { team in
            guard let index = team.people.firstIndex(where: { $0.account == account }) else { return }
            team.people[index].waiting = false
            team.people[index].role = role.rawValue
        }
    }

    func refuse(_ account: String, in space: URL) throws -> Team {
        try note("refuse", account)
        return try change(space) { $0.people.removeAll { $0.account == account } }
    }

    func setRole(_ role: SyncRole, of account: String, in space: URL) throws -> Team {
        try note("set_role", "\(account) \(role.rawValue)")
        return try set(role, of: account, in: space)
    }

    func removePerson(_ account: String, from space: URL) throws -> Team {
        try note("remove_person", account)
        return try change(space) { $0.people.removeAll { $0.account == account } }
    }

    func changeKey(of space: URL) throws -> Team { try note("change_key"); return try team(space) }

    func leave(_ space: URL) throws -> SyncStatus {
        try note("leave")
        current.spaces.removeAll { SyncModel.same($0.space, space) }
        return current
    }

    func passOwnership(of space: URL, to account: String) throws -> Team {
        try note("pass", account)
        return try change(space) { team in
            team.role = "admin"
            for index in team.people.indices {
                if team.people[index].you { team.people[index].role = "admin" }
                if team.people[index].account == account { team.people[index].role = "owner" }
            }
        }
    }

    func authors(of changes: [Int64], in space: URL) throws -> [ChangeAuthor] {
        if let signer { return changes.map { ChangeAuthor(change: $0, account: signer.lowercased(), name: signer, you: false) } }
        return signers.filter { changes.contains($0.change) }
    }

    func share(_ note: Node.ID, in space: URL, seconds: Int64?, through carrier: String) throws -> NewNoteLink {
        try self.note("share", "\(note) \(seconds.map(String.init) ?? "always") \(carrier)")
        shared.append(SharedNote(id: "s1", carrier: carrier, title: "Plan", space: nil, node: note, createdAt: 1_790_000_000, expiresAt: seconds.map { 1_790_000_000 + $0 }))
        return NewNoteLink(id: "s1", link: "https://knode.example.com/s/s1#a2V5")
    }

    func previewLink(to space: URL, project: Node.ID?, everything: Bool) throws -> SpaceLinkContents {
        SpaceLinkContents(name: project ?? "Work", notes: everything ? 352 : 12, documents: everything ? 7 : 0,
                          documentTitles: everything ? ["Bank statement", "Walden"] : [], others: everything ? 333 : 0, leftOut: everything ? 0 : 340, tooLarge: false, digest: "d12")
    }

    func share(_ space: URL, project: Node.ID?, everything: Bool, digest: String, seconds: Int64?, through carrier: String) throws -> NewNoteLink {
        try note("share_space", "\(project ?? "all") \(everything) \(digest) \(seconds.map(String.init) ?? "always") \(carrier)")
        shared.append(SharedNote(id: "s2", carrier: carrier, shows: project == nil ? "space" : "project", title: "Work", space: space.path, node: project,
                                 createdAt: 1_790_000_000, expiresAt: seconds.map { 1_790_000_000 + $0 }))
        return NewNoteLink(id: "s2", link: "https://knode.example.com/s/s2#a2V5")
    }

    func cloudStorage(of space: URL) throws -> CloudStorage? { storage }

    func links(showing note: Node.ID, in space: URL) throws -> [SharedNote] { shared.filter { $0.node == note || $0.shows == "space" } }

    func sharedNotes(of carrier: String) throws -> [SharedNote] {
        if let failure = failures["shared"] { throw failure }
        return shared.filter { $0.carrier == carrier }
    }

    func stopSharing(_ id: String, of carrier: String) throws -> [SharedNote] {
        try note("stop_sharing", id)
        if let failure = failures["stop_sharing"] { throw failure }
        shared.removeAll { $0.id == id }
        return shared
    }

    // MARK: What to show

    nonisolated static func synced(_ space: URL, carrier: String, state: String = "up_to_date", role: String = "owner") -> SyncedSpace {
        SyncedSpace(id: space.lastPathComponent, space: space.path(percentEncoded: false), carrier: carrier, state: state, role: role,
                    syncedAt: Int64(Date.now.timeIntervalSince1970 * 1000) - 60_000)
    }

    nonisolated static func invited() -> Invited {
        Invited(space: "s9", role: "editor", account: "grace", name: "Grace", expiresAt: 1_797_000_000)
    }

    nonisolated static func team(_ role: String = "owner") -> Team {
        Team(id: "s1", role: role, people: [
            TeamPerson(account: "zoe", name: "Zoe", code: "zzzz-yyyy-xxxx-wwww", role: "reader"),
            TeamPerson(account: "ada", name: "Ada", code: "abcd-efgh-ijkl-mnop", role: role, you: true),
            TeamPerson(account: "grace", name: "Grace", code: "qrst-uvwx-yzab-cdef", knownAs: "Admiral", role: role == "owner" ? "admin" : "owner"),
            TeamPerson(account: "alan", name: "Alan", code: "2345-6723-4567-2345", role: "editor", waiting: true),
        ])
    }
}

/// A keychain in memory.
final class FakePhrases: PhraseStore, @unchecked Sendable {
    var kept: String?
    var fails = false

    init(_ kept: String? = nil) { self.kept = kept }

    func phrase() throws -> String? { kept }

    func save(_ phrase: String) throws {
        if fails { throw PhraseKeychain.Failure.keychain(-34018) }
        if let kept, kept != phrase { throw PhraseKeychain.Failure.another }
        kept = phrase
    }
}
