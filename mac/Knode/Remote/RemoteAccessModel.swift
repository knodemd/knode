import Foundation
import Observation

/// Settings > Remote access: whether it is on, what waits for the person, and who is connected.
@MainActor
@Observable
final class RemoteAccessModel {
    enum State: Equatable {
        case loading
        case loaded
        case serviceStopped
    }

    private(set) var state = State.loading
    private(set) var status: RemoteStatus?
    /// What Tailscale would do, once the person asked to set it up and until they answer.
    private(set) var plan: RemotePlan?
    private(set) var requests: [RemoteRequest] = []
    private(set) var connections: [RemoteConnection] = []
    private(set) var isBusy = false
    /// The request whose code was typed: the person now chooses its spaces.
    private(set) var found: RemoteRequest?
    /// The name of the agent approved last, until the next request.
    private(set) var approved: String?
    var code = ""
    /// What the found request may do in each space. Nothing is chosen for the person.
    var levels: [URL: GrantLevel] = [:]
    var errorMessage: String?

    @ObservationIgnored private let client: any RemoteAccessClient
    /// The code `found` was found with.
    @ObservationIgnored private var foundCode = ""

    init(client: any RemoteAccessClient = ServiceRemoteAccess()) {
        self.client = client
    }

    var canApprove: Bool {
        found != nil && !isBusy && levels.values.contains { $0 != .none }
    }

    func load() async {
        do {
            let status = try await client.status()
            let requests = status.enabled ? try await client.requests() : []
            let connections = try await client.connections()
            if self.status != status { self.status = status }
            if self.requests != requests { self.requests = requests }
            if self.connections != connections { self.connections = connections }
            state = .loaded
        } catch let error as ServiceError where error.meansNotRunning {
            state = .serviceStopped
        } catch {
            state = .loaded
            errorMessage = error.localizedDescription
        }
    }

    /// Reads it again every few seconds while the pane is on screen: a request comes from outside.
    func watch(every pause: Duration = .seconds(3)) async {
        while !Task.isCancelled {
            await load()
            try? await Task.sleep(for: pause)
        }
    }

    func preparePlan() async {
        await perform { self.plan = try await self.client.plan() }
    }

    func cancelPlan() {
        plan = nil
        errorMessage = nil
    }

    func turnOn(_ way: RemoteWay) async {
        await perform {
            self.status = try await self.client.turnOn(way)
            self.plan = nil
        }
    }

    func turnOff() async {
        forget()
        await perform { self.status = try await self.client.turnOff() }
    }

    /// Looks for the request that shows the code the person typed.
    func find() async {
        let typed = code.trimmingCharacters(in: .whitespaces)
        guard !typed.isEmpty else { return }
        approved = nil
        await perform {
            self.found = nil
            self.levels = [:]
            self.found = try await self.client.find(code: typed)
            self.foundCode = typed
        }
    }

    func approve() async {
        guard canApprove else { return }
        await perform {
            let connection = try await self.client.approve(code: self.foundCode, spaces: self.levels)
            self.forget()
            self.approved = connection.agent
        }
    }

    func deny(_ request: RemoteRequest) async {
        if found?.id == request.id { forget() }
        await perform { try await self.client.deny(request.id) }
    }

    func denyAll() async {
        forget()
        await perform { try await self.client.denyAll() }
    }

    func revoke(_ connection: RemoteConnection) async {
        await perform { try await self.client.revoke(connection.id) }
    }

    /// Goes back to asking for a code.
    func forget() {
        found = nil
        foundCode = ""
        code = ""
        levels = [:]
        approved = nil
    }

    private func perform(_ work: @escaping () async throws -> Void) async {
        isBusy = true
        errorMessage = nil
        do {
            try await work()
        } catch let error as ServiceError where error.meansNotRunning {
            state = .serviceStopped
        } catch {
            errorMessage = error.localizedDescription
        }
        isBusy = false
        await load()
    }
}
