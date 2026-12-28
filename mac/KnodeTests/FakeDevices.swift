import Foundation
@testable import Knode

/// Devices without a service: it keeps what it was asked, and answers as Knode Service does.
@MainActor
final class FakeDevices: DevicesClient {
    var place = DevicesHost(kind: "here", ready: false, readiness: "ready", url: "https://mac.example.ts.net:8443")
    var phrase: String?
    var known = DeviceList(devices: [
        .init(id: "d1", name: "MacBook Pro de Ada", current: true, createdAt: 1_790_000_000, lastSeenAt: Int64(Date.now.timeIntervalSince1970)),
        .init(id: "d2", name: "iPhone de Ada", current: false, createdAt: 1_790_100_000, lastSeenAt: Int64(Date.now.timeIntervalSince1970) - 7200),
        .init(id: "d3", name: "iPad", current: false, createdAt: 1_790_100_000, lastSeenAt: Int64(Date.now.timeIntervalSince1970) - 9 * 86400),
        .init(id: "d4", name: "studio", current: false, createdAt: 1_790_100_000, lastSeenAt: Int64(Date.now.timeIntervalSince1970) - 30),
    ])
    /// What the other device does next.
    var next: ConnectingDevice?
    var calls: [String] = []
    var failures: [String: ServiceError] = [:]
    /// Getting ready waits here until the test lets it go.
    var holdsStart = false
    var holdsConnect = false
    private var made = 0
    /// The sync that learns of the server once it is ready.
    weak var sync: FakeSync?

    static let link = "knode://pair#v1.aHR0cHM6Ly9tYWMuZXhhbXBsZS50cy5uZXQ6ODQ0Mw.3q2-796tvu_erb7v3q2-796tvu_erb7v3q2-796tvu8"

    private func note(_ method: String, _ detail: String = "") throws {
        calls.append(detail.isEmpty ? method : "\(method) \(detail)")
        if let failure = failures.removeValue(forKey: method) { throw failure }
    }

    func device(_ state: ConnectingDevice.State, connected: Bool = false, name: String? = "iPhone de Ada", number: String? = "042917", spaces: [ConnectingDevice.Space]? = nil) -> ConnectingDevice {
        ConnectingDevice(id: "p\(made)", state: state, expiresAt: Int64(Date.now.timeIntervalSince1970) + 587, name: state == .waiting ? nil : name,
                         number: state == .asking ? number : nil, connected: connected, spaces: spaces)
    }

    func host() throws -> DevicesHost {
        if let failure = failures["host"] { throw failure }
        return place
    }

    /// The place has an account already, whose phrase only the person has.
    var opensWith: String?

    func startHost(name: String?, phrase: String?) async throws -> DevicesHostStarted {
        try note("host_start", (name ?? "") + (phrase == nil ? "" : " with a phrase"))
        while holdsStart { try await Task.sleep(for: .milliseconds(5)) }
        if let opensWith, phrase != opensWith {
            throw FakeSync.failure(phrase == nil ? "devices_phrase_needed" : "sync_unknown_account")
        }
        let made = opensWith == nil ? self.phrase : nil
        place.ready = true
        place.running = true
        place.carrier = "c1"
        if let sync, sync.current.carriers.isEmpty {
            sync.current.carriers = [SyncCarrier(id: "c1", kind: "cloud", url: place.url, account: "ada", device: "d1")]
            sync.kept = opensWith ?? self.phrase
        }
        return DevicesHostStarted(phrase: made, host: place)
    }

    func clearHost() throws -> DevicesHost {
        try note("host_clear")
        opensWith = nil
        return place
    }

    func stopHost() throws -> DevicesHost {
        try note("host_stop")
        if let failure = failures["host_stop always"] { throw failure }
        place = DevicesHost(kind: "here", ready: false, readiness: "ready")
        return place
    }

    func connect(_ spaces: [URL], carrier: String?) async throws -> ConnectingDevice {
        try note("connect", (spaces.map(\.lastPathComponent) + [carrier].compactMap { $0 }).joined(separator: " "))
        while holdsConnect { try await Task.sleep(for: .milliseconds(5)) }
        for space in spaces where sync?.current.spaces.contains(where: { SyncModel.same($0.space, space) }) == false {
            sync?.current.spaces.append(FakeSync.synced(space, carrier: "c1", state: "syncing"))
        }
        made += 1
        var answer = device(.waiting)
        answer.link = Self.link
        next = device(.waiting)
        return answer
    }

    func connecting(_ id: String) throws -> ConnectingDevice {
        if let failure = failures["connecting"] { throw failure }
        return next ?? device(.waiting)
    }

    func approve(_ id: String, number: String) throws -> ConnectingDevice {
        try note("approve", "\(id) \(number)")
        next = device(.approved)
        return device(.approved)
    }

    func refuse(_ id: String) throws -> ConnectingDevice {
        try note("refuse", id)
        return device(.refused)
    }

    func accept(_ id: String) throws -> ConnectingDevice {
        try note("accept", id)
        next = device(.approved)
        return next!
    }

    func join(_ link: String) throws -> ConnectingDevice {
        try note("join", link)
        next = device(.asking, name: "https://mac.example.ts.net:8443")
        return next!
    }

    func list() throws -> DeviceList {
        if let failure = failures["list"] { throw failure }
        return known
    }

    func remove(_ id: String) throws -> DeviceList {
        try note("remove", id)
        known.devices.removeAll { $0.id == id }
        return known
    }

    func rename(_ id: String, to name: String) throws -> DeviceList {
        try note("rename", "\(id) \(name)")
        for index in known.devices.indices where known.devices[index].id == id { known.devices[index].name = name }
        return known
    }
}
