import Foundation
import Observation

/// The people of one space, and what the person may do about each.
@MainActor
@Observable
final class TeamModel {
    enum State: Equatable {
        case loading, loaded, serviceStopped
    }

    let space: URL
    private(set) var state = State.loading
    private(set) var team: Team?
    private(set) var invites: [TeamInvite] = []
    private(set) var isBusy = false
    var errorMessage: String?

    @ObservationIgnored let sync: SyncModel
    @ObservationIgnored private var client: any SyncClient { sync.client }

    init(space: URL, sync: SyncModel) {
        self.space = space
        self.sync = sync
    }

    var mine: SyncRole { team?.mine ?? .reader }
    /// Those in the space, owners first and by name after.
    var members: [TeamPerson] {
        (team?.people ?? []).filter { !$0.waiting }.sorted { a, b in
            let (x, y) = (Self.order(a), Self.order(b))
            return x == y ? a.title.localizedStandardCompare(b.title) == .orderedAscending : x < y
        }
    }

    var waiting: [TeamPerson] { (team?.people ?? []).filter(\.waiting) }

    private static func order(_ person: TeamPerson) -> Int {
        person.person.flatMap { SyncRole.allCases.firstIndex(of: $0) } ?? SyncRole.allCases.count
    }

    /// Whether another person has the same name, so both show their code.
    func isAmbiguous(_ person: TeamPerson) -> Bool {
        person.name.isEmpty || (team?.people ?? []).filter { $0.name == person.name }.count > 1
    }

    /// Whether the person may leave: an owner only when there is another.
    var canLeave: Bool {
        guard team != nil else { return false }
        return mine != .owner || members.contains { !$0.you && $0.person == .owner }
    }

    func canChange(_ person: TeamPerson) -> Bool {
        !person.you && !person.waiting && person.person.map(mine.manages) == true
    }

    /// Whether giving this person a role asks to compare codes first.
    static func comparesBefore(_ role: SyncRole) -> Bool { role == .admin }

    func load() async {
        do {
            let team = try await client.people(in: space)
            let invites = team.mine.managesPeople ? try await client.invites(to: space) : []
            if self.team != team { self.team = team }
            if self.invites != invites { self.invites = invites }
            state = .loaded
            errorMessage = nil
        } catch let error as ServiceError where error.meansNotRunning {
            state = .serviceStopped
        } catch {
            state = .loaded
            errorMessage = SyncText.error(error)
        }
    }

    func watch(every pause: Duration = .seconds(5)) async {
        while !Task.isCancelled {
            if !isBusy { await load() }
            try? await Task.sleep(for: pause)
        }
    }

    func invite(role: SyncRole, days: Int) async -> NewInvite? {
        var made: NewInvite?
        await perform {
            made = try await self.client.invite(to: self.space, role: role, seconds: Int64(days) * 86400)
            self.invites = try await self.client.invites(to: self.space)
        }
        return made
    }

    func cancel(_ invite: TeamInvite) async {
        await perform { self.invites = try await self.client.cancelInvite(invite.id, to: self.space) }
    }

    @discardableResult
    func letIn(_ person: TeamPerson, as role: SyncRole) async -> Bool {
        guard mine.gives.contains(role) else { return false }
        return await perform { self.team = try await self.client.letIn(person.account, to: self.space, role: role) }
    }

    func refuse(_ person: TeamPerson) async {
        await perform { self.team = try await self.client.refuse(person.account, in: self.space) }
    }

    @discardableResult
    func setRole(_ role: SyncRole, of person: TeamPerson) async -> Bool {
        await perform { self.team = try await self.client.setRole(role, of: person.account, in: self.space) }
    }

    func remove(_ person: TeamPerson) async {
        await perform { self.team = try await self.client.removePerson(person.account, from: self.space) }
    }

    @discardableResult
    func passOn(to person: TeamPerson) async -> Bool {
        await perform { self.team = try await self.client.passOwnership(of: self.space, to: person.account) }
    }

    func changeKey() async {
        await perform { self.team = try await self.client.changeKey(of: self.space) }
    }

    @discardableResult
    private func perform(_ work: @escaping () async throws -> Void) async -> Bool {
        isBusy = true
        errorMessage = nil
        defer { isBusy = false }
        do {
            try await work()
            await sync.refresh()
            return true
        } catch let error as ServiceError where error.meansNotRunning {
            state = .serviceStopped
        } catch {
            errorMessage = SyncText.error(error)
        }
        return false
    }
}
