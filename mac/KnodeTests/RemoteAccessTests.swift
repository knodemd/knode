import AppKit
import Foundation
import SwiftUI
import Testing
@testable import Knode

/// Remote access without a service: it keeps what it was asked.
@MainActor
final class FakeRemoteAccess: RemoteAccessClient {
    var current = RemoteStatus(enabled: false, listening: false, port: 47821, address: nil, tailscale: false, problem: nil, waiting: 0)
    var nextPlan = RemotePlan(readiness: "ready", advice: nil, publicUrl: "https://mac.example.ts.net",
                              command: "tailscale funnel --bg --https=443 http://127.0.0.1:47821")
    var waiting: [RemoteRequest] = []
    var connected: [RemoteConnection] = []
    var code = "K7F-3QX"
    var calls: [String] = []
    var given: [URL: GrantLevel] = [:]
    var failure: ServiceError?

    private func note(_ call: String) throws {
        calls.append(call)
        if let failure { throw failure }
    }

    func status() throws -> RemoteStatus {
        if let failure { throw failure }
        return current
    }
    func plan() throws -> RemotePlan { try note("plan"); return nextPlan }
    func turnOn(_ way: RemoteWay) throws -> RemoteStatus {
        try note("on \(way)")
        current.enabled = true
        current.listening = true
        current.address = "https://mac.example.ts.net/mcp"
        return current
    }
    func turnOff() throws -> RemoteStatus {
        try note("off")
        current.enabled = false
        current.listening = false
        return current
    }
    func requests() -> [RemoteRequest] { waiting }
    func find(code: String) throws -> RemoteRequest {
        try note("find \(code)")
        guard code == self.code, let first = waiting.first else {
            throw ServiceError.remote(code: -32602, kind: nil, message: "No request shows that code now", later: [])
        }
        return first
    }
    func approve(code: String, spaces: [URL: GrantLevel]) throws -> RemoteConnection {
        try note("approve \(code)")
        given = spaces
        let made = Self.connection("remote-claude", used: nil, finished: false)
        connected = [made]
        waiting = []
        return made
    }
    func deny(_ request: RemoteRequest.ID) throws {
        try note("deny \(request)")
        waiting.removeAll { $0.id == request }
    }
    func denyAll() throws {
        try note("deny all")
        waiting = []
    }
    func connections() -> [RemoteConnection] { connected }
    func revoke(_ connection: RemoteConnection.ID) throws {
        try note("revoke \(connection)")
        connected.removeAll { $0.id == connection }
    }

    static func request(_ id: String = "r1", site: String? = "claude.ai", here: Bool = false) -> RemoteRequest {
        let now = Int64(Date.now.timeIntervalSince1970 * 1000)
        return RemoteRequest(id: id, name: site == nil ? "Inspector" : "Claude", site: site, returnsTo: here ? "localhost" : "claude.ai",
                             returnsToThisComputer: here, createdAt: now - 20_000, expiresAt: now + 580_000)
    }

    static func connection(_ agent: String, used: Int64? = Int64(Date.now.timeIntervalSince1970 * 1000) - 3_600_000, finished: Bool = true) -> RemoteConnection {
        RemoteConnection(id: "c-\(agent)", agent: agent, name: "Claude", site: "claude.ai", returnsTo: "claude.ai", createdAt: 1, lastUsedAt: used, finished: finished,
                         spaces: [.init(space: "/tmp/Work.knode", level: .write), .init(space: "/tmp/Home.knode", level: GrantLevel.none)])
    }
}

@MainActor
struct RemoteAccessTests {
    let fake = FakeRemoteAccess()
    let work = URL(filePath: "/tmp/Work.knode")
    let home = URL(filePath: "/tmp/Home.knode")

    @Test func nothingIsTurnedOnBeforeThePersonAgrees() async {
        let model = RemoteAccessModel(client: fake)
        await model.load()
        #expect(model.status?.enabled == false)
        await model.preparePlan()
        #expect(model.plan?.isReady == true)
        #expect(fake.calls == ["plan"])
        model.cancelPlan()
        #expect(model.plan == nil)
        await model.preparePlan()
        await model.turnOn(.tailscale(address: "https://mac.example.ts.net"))
        #expect(model.status?.address == "https://mac.example.ts.net/mcp")
        #expect(model.plan == nil)
        await model.turnOff()
        #expect(model.status?.enabled == false)
    }

    @Test func approvingNeedsTheCodeAndASpace() async {
        fake.current.enabled = true
        fake.waiting = [FakeRemoteAccess.request()]
        let model = RemoteAccessModel(client: fake)
        await model.load()
        #expect(model.requests.count == 1)
        // A request that waits cannot be approved without its code.
        #expect(!model.canApprove)
        await model.approve()
        #expect(!fake.calls.contains { $0.hasPrefix("approve") })

        model.code = "AAA-AAA"
        await model.find()
        #expect(model.found == nil)
        #expect(model.errorMessage == "No request shows that code now.")

        model.code = " K7F-3QX "
        await model.find()
        #expect(model.found?.name == "Claude")
        #expect(model.errorMessage == nil)
        // Nothing is chosen for the person.
        #expect(model.levels.isEmpty && !model.canApprove)
        model.levels[home] = GrantLevel.none
        #expect(!model.canApprove)
        model.levels[work] = .read
        await model.approve()
        #expect(fake.calls.last == "approve K7F-3QX")
        #expect(fake.given[work] == .read)
        #expect(model.approved == "remote-claude")
        #expect(model.found == nil && model.code.isEmpty && model.levels.isEmpty)
        #expect(model.connections.first?.lastUse == "Has not finished signing in")
    }

    @Test func denyingAndRevokingTakeThemOffTheList() async {
        fake.current.enabled = true
        fake.waiting = [FakeRemoteAccess.request()]
        fake.connected = [FakeRemoteAccess.connection("claude")]
        let model = RemoteAccessModel(client: fake)
        await model.load()
        #expect(model.connections[0].access == "Work: Read and Write")
        await model.deny(model.requests[0])
        await model.revoke(model.connections[0])
        #expect(model.requests.isEmpty && model.connections.isEmpty)
        #expect(fake.calls == ["deny r1", "revoke c-claude"])

        fake.waiting = [FakeRemoteAccess.request("r2"), FakeRemoteAccess.request("r3")]
        await model.load()
        await model.denyAll()
        #expect(model.requests.isEmpty && fake.calls.last == "deny all")
    }

    /// The name of a remote agent is only what it says, wherever it is shown.
    @Test func aRemoteAgentIsShownAsRemoteWithItsClaim() async {
        struct Agents: AgentDirectory {
            func agents() -> [AgentInfo] {
                ["cursor", "remote-cursor"].map {
                    AgentInfo(id: $0, name: $0, kind: $0 == "cursor" ? "cursor" : "remote", createdAt: 0, keys: [], spaces: [])
                }
            }
            func setLevel(_ level: GrantLevel, for agent: String, in space: URL) {}
            func revoke(_ agent: String) {}
        }
        var connection = FakeRemoteAccess.connection("remote-cursor")
        connection.name = "Cursor"
        connection.site = nil
        let model = AgentsModel(directory: Agents(), command: { fatalError("not run") }, startService: {}, remote: { [connection] in [connection] })
        await model.load()
        #expect(model.agents.map(\.isRemote) == [false, true])
        #expect(model.claims == ["remote-cursor": "It calls itself “Cursor”. Knode cannot check that."])
        #expect(FakeRemoteAccess.request().who == "It calls itself “Claude”. It is an app of claude.ai. The browser goes back to claude.ai.")
    }

    @Test func aStoppedServiceIsSaid() async {
        fake.failure = .unavailable("no socket")
        let model = RemoteAccessModel(client: fake)
        await model.load()
        #expect(model.state == .serviceStopped)
    }

    @Test func readsWhatTheServiceSends() throws {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let request = try decoder.decode(RemoteRequest.self, from: Data("""
        {"id":"x","name":"Phone","site":null,"returns_to":"localhost","returns_to_this_computer":true,"created_at":1,"expires_at":2}
        """.utf8))
        #expect(request.who.contains("cannot check that"))
        let plan = try decoder.decode(RemotePlan.self, from: Data("""
        {"readiness":"not_running","advice":"Open Tailscale.","program":"/x","public_url":null,"https_port":null,"command":null}
        """.utf8))
        #expect(!plan.isReady)
    }

    /// Draws the pane in light and dark to the folder in `KNODE_SHOTS`, to look at it.
    @Test(.enabled(if: ProcessInfo.processInfo.environment["KNODE_SHOTS"] != nil))
    func drawsThePane() async throws {
        let folder = URL(filePath: try #require(ProcessInfo.processInfo.environment["KNODE_SHOTS"]), directoryHint: .isDirectory)
        let spaces = [RemoteSpace(url: work, name: "Work"), RemoteSpace(url: home, name: "Home")]
        let setup = RemoteAccessModel(client: FakeRemoteAccess())
        await setup.load()
        await setup.preparePlan()

        let missing = FakeRemoteAccess()
        missing.nextPlan = RemotePlan(readiness: "not_installed", advice: "Install Tailscale from https://tailscale.com/download, open it and sign in. It is free for personal use. Then try again.")
        let advice = RemoteAccessModel(client: missing)
        await advice.load()
        await advice.preparePlan()

        let busy = FakeRemoteAccess()
        _ = try busy.turnOn(.asBefore)
        busy.waiting = [FakeRemoteAccess.request(), FakeRemoteAccess.request("r2", site: nil, here: true)]
        busy.connected = [FakeRemoteAccess.connection("claude"), FakeRemoteAccess.connection("chatgpt", used: nil)]
        let on = RemoteAccessModel(client: busy)
        await on.load()

        let choosing = RemoteAccessModel(client: busy)
        choosing.code = "K7F-3QX"
        await choosing.load()
        await choosing.find()
        choosing.levels[work] = .read

        for (name, model) in [("setup", setup), ("advice", advice), ("on", on), ("choosing", choosing)] {
            for (mode, appearance) in [("light", NSAppearance.Name.aqua), ("dark", .darkAqua)] {
                let view = VStack(alignment: .leading, spacing: KSpace.x6) { RemoteAccessSections(remote: model, spaces: spaces) }
                    .padding(KSpace.x8)
                    .frame(width: 670, alignment: .topLeading)
                    .knodeTheme(background: true)
                    .environment(\.colorScheme, mode == "dark" ? .dark : .light)
                let host = NSHostingView(rootView: view)
                let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 670, height: 900), styleMask: [.borderless], backing: .buffered, defer: false)
                window.appearance = NSAppearance(named: appearance)
                window.contentView = host
                window.setContentSize(host.fittingSize)
                host.layoutSubtreeIfNeeded()
                try await Task.sleep(for: .milliseconds(300))
                let image = try #require(host.bitmapImageRepForCachingDisplay(in: host.bounds))
                host.cacheDisplay(in: host.bounds, to: image)
                let png = try #require(image.representation(using: .png, properties: [:]))
                try png.write(to: folder.appending(path: "remote-\(name)-\(mode).png"))
            }
        }
    }
}
