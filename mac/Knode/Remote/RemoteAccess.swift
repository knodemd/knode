import Foundation

/// Remote access: agents that do not run on this Mac, such as claude.ai, Claude on a phone and
/// ChatGPT (`PROTOCOL.md`, "Remote access"). Knode Service does all of it; the app only shows it
/// and answers for the person.
protocol RemoteAccessClient: Sendable {
    func status() async throws -> RemoteStatus
    /// What Tailscale would do. Changes nothing.
    func plan() async throws -> RemotePlan
    /// Turns it on: with Tailscale at the address the person saw in the plan, with a proxy of
    /// their own, or, with neither, as it was set up before.
    func turnOn(_ way: RemoteWay) async throws -> RemoteStatus
    func turnOff() async throws -> RemoteStatus
    func requests() async throws -> [RemoteRequest]
    /// The request whose browser page shows `code`.
    func find(code: String) async throws -> RemoteRequest
    func approve(code: String, spaces: [URL: GrantLevel]) async throws -> RemoteConnection
    func deny(_ request: RemoteRequest.ID) async throws
    /// Refuses every request that waits.
    func denyAll() async throws
    func connections() async throws -> [RemoteConnection]
    func revoke(_ connection: RemoteConnection.ID) async throws
}

/// How remote access is made reachable.
enum RemoteWay: Hashable, Sendable {
    case asBefore
    case tailscale(address: String)
    case proxy(address: String)
}

/// `remote.status`.
struct RemoteStatus: Hashable, Sendable, Decodable {
    var enabled: Bool
    var listening: Bool
    var port: Int
    /// The address to give an agent, once it was set up.
    var address: String?
    var tailscale: Bool
    var problem: String?
    var waiting: Int
}

/// `remote.plan`: whether Tailscale can publish Knode, and how.
struct RemotePlan: Hashable, Sendable, Decodable {
    var readiness: String
    var advice: String?
    var publicUrl: String?
    var command: String?

    /// What to do about it, in the app's language.
    var adviceText: String? { advice.map { CoreText.text("remote.\(readiness)", fallback: $0) } }

    var isReady: Bool { readiness == "ready" && publicUrl != nil }
}

/// A request waiting for the person. The service never says its code: the person reads it in the
/// browser, so nobody approves a request they did not start.
struct RemoteRequest: Hashable, Sendable, Decodable, Identifiable {
    var id: String
    var name: String
    /// The site that backs the name; `nil` when the app only says it of itself.
    var site: String?
    var returnsTo: String
    var returnsToThisComputer: Bool
    var createdAt: Int64
    var expiresAt: Int64

    /// Who asks, as far as Knode can tell.
    var who: String { RemoteClaim.text(name, site: site) + " " + String(localized: "The browser goes back to \(returnsTo).") }
}

/// What an app says of itself: always shown as that, never as a fact.
enum RemoteClaim {
    static func text(_ name: String, site: String?) -> String {
        let origin = site.map { String(localized: "It is an app of \($0).") } ?? String(localized: "Knode cannot check that.")
        return String(localized: "It calls itself “\(name)”.") + " " + origin
    }
}

/// An agent connected from elsewhere.
struct RemoteConnection: Hashable, Sendable, Decodable, Identifiable {
    struct Grant: Hashable, Sendable, Decodable {
        var space: String
        var level: GrantLevel?
    }

    var id: String
    /// Its name in Knode: the author of its changes.
    var agent: String
    var name: String
    var site: String?
    var returnsTo: String
    var createdAt: Int64
    var lastUsedAt: Int64?
    var finished: Bool
    var spaces: [Grant]

    /// Who it says it is.
    var claim: String { RemoteClaim.text(name, site: site) }

    /// When it was last used, for people.
    var lastUse: String {
        if let lastUsedAt {
            return String(localized: "Last used \(Date(unixMilliseconds: lastUsedAt).formatted(.relative(presentation: .named)))")
        }
        return finished ? String(localized: "Not used yet") : String(localized: "Has not finished signing in")
    }

    /// The spaces it may use, for people: `Work: Read, Home: Read and Write`.
    var access: String {
        let open = spaces.compactMap { grant -> String? in
            guard let level = grant.level, level != .none else { return nil }
            let name = URL(filePath: grant.space).deletingPathExtension().lastPathComponent
            return "\(name): \(level.title)"
        }
        return open.isEmpty ? String(localized: "No access to any space") : open.joined(separator: ", ")
    }
}

/// Remote access through Knode Service, as the person.
struct ServiceRemoteAccess: RemoteAccessClient {
    var socketURL: URL = KnodeHome.current.socketURL
    var person: String = CoreSpaceStore.currentUserName

    private var by: JSONValue { ["kind": "person", "actor": .string(person)] }

    func status() async throws -> RemoteStatus { try await call("remote.status") }

    func plan() async throws -> RemotePlan { try await call("remote.plan") }

    func turnOn(_ way: RemoteWay) async throws -> RemoteStatus {
        switch way {
        case .asBefore: try await call("remote.turn_on")
        case .tailscale(let address): try await call("remote.turn_on", ["tailscale": .string(address)])
        case .proxy(let address): try await call("remote.turn_on", ["public_url": .string(address)])
        }
    }

    func turnOff() async throws -> RemoteStatus { try await call("remote.turn_off") }

    func requests() async throws -> [RemoteRequest] { try await call("remote.requests") }

    func find(code: String) async throws -> RemoteRequest { try await call("remote.find", ["code": .string(code)]) }

    func approve(code: String, spaces: [URL: GrantLevel]) async throws -> RemoteConnection {
        let list = spaces.filter { $0.value != .none }
            .map { (path: ServiceSpaceStore.path(of: $0.key), level: $0.value.rawValue) }
            .sorted { $0.path < $1.path }
            .map { JSONValue.object(["space": .string($0.path), "level": .string($0.level)]) }
        return try await call("remote.approve", ["code": .string(code), "spaces": .array(list), "by": by])
    }

    func deny(_ request: RemoteRequest.ID) async throws {
        let _: Done = try await call("remote.deny", ["request": .string(request)])
    }

    func denyAll() async throws { let _: Done = try await call("remote.deny_all") }

    func connections() async throws -> [RemoteConnection] { try await call("remote.connections") }

    func revoke(_ connection: RemoteConnection.ID) async throws {
        let _: Done = try await call("remote.revoke", ["connection": .string(connection), "by": by])
    }

    private struct Done: Decodable, Sendable {}

    private func call<Result: Decodable & Sendable>(_ method: String, _ params: [String: JSONValue] = [:]) async throws -> Result {
        let connection = try ServiceConnection.connect(to: socketURL)
        defer { connection.close() }
        return try await connection.call(method, params, as: Result.self)
    }
}
