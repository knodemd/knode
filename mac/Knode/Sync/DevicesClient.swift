import Foundation

/// The devices of the person, through Knode Service (`PROTOCOL.md`, "Devices"): connecting one with a
/// QR, the list of them, and where they meet.
protocol DevicesClient: Sendable {
    /// Where the devices meet, or would. Changes nothing.
    func host() async throws -> DevicesHost
    /// Gets that place ready. The first time it may take two minutes.
    /// `phrase` is for a place that has the person's account when this Mac forgot it: without it,
    /// that is `devices_phrase_needed`.
    func startHost(name: String?, phrase: String?) async throws -> DevicesHostStarted
    /// Empties the place on this Mac, for a person who lost the phrase. Only one that Knode runs.
    func clearHost() async throws -> DevicesHost
    func stopHost() async throws -> DevicesHost
    /// Opens a pairing with the link of its QR, and adds `spaces` to sync.
    func connect(_ spaces: [URL], carrier: String?) async throws -> ConnectingDevice
    func connecting(_ id: String) async throws -> ConnectingDevice
    /// Lets the device in, only if `number` is the one it shows.
    func approve(_ id: String, number: String) async throws -> ConnectingDevice
    func refuse(_ id: String) async throws -> ConnectingDevice
    /// On the device that joins: the notes are of its person, so it is set up.
    func accept(_ id: String) async throws -> ConnectingDevice
    /// Asks to come in with the code another device shows.
    func join(_ link: String) async throws -> ConnectingDevice
    func list() async throws -> DeviceList
    func remove(_ id: String) async throws -> DeviceList
    func rename(_ id: String, to name: String) async throws -> DeviceList
}

struct DevicesHost: Hashable, Sendable, Decodable {
    /// `server` when sync uses one already, `here` for Knode Cloud on this Mac.
    var kind = "here"
    var ready = false
    var readiness = "ready"
    /// What to do, in the core's words.
    var advice: String?
    var url: String?
    var carrier: String?
    var running = false
    /// Knode runs the one on this Mac, and not something else, so Knode may empty it.
    var ours: Bool?
    /// What is wrong with it now. The service tries again by itself.
    var error: String?

    /// Something outside Knode is missing, so it cannot be started.
    var isBlocked: Bool { !ready && readiness != "ready" }
    /// The devices meet on this Mac.
    var isThisMac: Bool { kind == "here" && carrier != nil }
}

struct DevicesHostStarted: Sendable, Decodable {
    var phrase: String?
    var host: DevicesHost
}

/// One device on its way in, from either side.
struct ConnectingDevice: Hashable, Sendable, Decodable {
    enum State: String, Sendable, Decodable {
        case waiting, asking, confirming, approved, refused, expired, failed
    }

    /// A space the device that joins was given.
    struct Space: Hashable, Sendable, Decodable, Identifiable {
        var id: String
        var space: String?
        var error: String?
    }

    var id: String
    var state: State
    var expiresAt: Int64
    /// The text of the QR, only when it was just made. A secret.
    var link: String?
    var name: String?
    var number: String?
    /// Whose notes come to the device that joins, and the code others know them by.
    var person: String?
    var personCode: String?
    var connected = false
    var error: String?
    var errorKind: String?
    var spaces: [Space]?
}

struct DeviceList: Hashable, Sendable, Decodable {
    struct Device: Hashable, Sendable, Decodable, Identifiable {
        var id: String
        var name: String
        var current: Bool
        /// In seconds since 1970.
        var createdAt: Int64
        var lastSeenAt: Int64
    }

    /// A server that did not answer, whose devices are missing.
    struct Silent: Hashable, Sendable, Decodable {
        var carrier: String
        var url: String
        var error: String
    }

    var devices: [Device] = []
    var silent: [Silent]?
}

/// The devices through Knode Service. Each call has a connection of its own: getting ready takes long.
struct ServiceDevices: DevicesClient {
    var socketURL: URL = KnodeHome.current.socketURL

    func host() async throws -> DevicesHost { try await call("host") }
    func startHost(name: String?, phrase: String?) async throws -> DevicesHostStarted {
        var params: [String: JSONValue] = [:]
        if let name { params["name"] = .string(name) }
        if let phrase { params["phrase"] = .string(phrase) }
        return try await call("host_start", params)
    }
    func clearHost() async throws -> DevicesHost { try await call("host_clear") }
    func stopHost() async throws -> DevicesHost { try await call("host_stop") }

    func connect(_ spaces: [URL], carrier: String?) async throws -> ConnectingDevice {
        var params: [String: JSONValue] = ["spaces": .array(spaces.map { .string(ServiceSpaceStore.path(of: $0)) })]
        if let carrier { params["carrier"] = .string(carrier) }
        return try await call("connect", params)
    }

    func connecting(_ id: String) async throws -> ConnectingDevice { try await call("connecting", ["id": .string(id)]) }
    func approve(_ id: String, number: String) async throws -> ConnectingDevice { try await call("approve", ["id": .string(id), "number": .string(number)]) }
    func refuse(_ id: String) async throws -> ConnectingDevice { try await call("refuse", ["id": .string(id)]) }
    func accept(_ id: String) async throws -> ConnectingDevice { try await call("accept", ["id": .string(id)]) }
    func join(_ link: String) async throws -> ConnectingDevice { try await call("join", ["link": .string(link)]) }
    func list() async throws -> DeviceList { try await call("list") }
    func remove(_ id: String) async throws -> DeviceList { try await call("remove", ["id": .string(id)]) }
    func rename(_ id: String, to name: String) async throws -> DeviceList { try await call("rename", ["id": .string(id), "name": .string(name)]) }

    private func call<Result: Decodable & Sendable>(_ method: String, _ params: [String: JSONValue] = [:]) async throws -> Result {
        let connection = try ServiceConnection.connect(to: socketURL)
        defer { connection.close() }
        return try await connection.call("devices.\(method)", params, as: Result.self)
    }
}
