import AppKit
import CoreImage
import Foundation
import SwiftUI
import Testing
@testable import Knode

/// The devices over the fakes of both models.
@MainActor
struct DevicesBench {
    let bench: SyncBench
    let client = FakeDevices()
    let devices: DevicesModel

    init(offersCloud: Bool = false) {
        bench = SyncBench(offersCloud: offersCloud)
        devices = DevicesModel(client: client, sync: bench.sync)
        client.sync = bench.client
        client.phrase = FakeSync.words
    }

    var sync: SyncModel { bench.sync }

    func connect(_ names: [String] = ["Home", "Work"], hidden: [String] = []) -> ConnectDeviceModel {
        let bench = bench
        let model = ConnectDeviceModel(devices: devices, spaces: names.map { DeviceSpace(url: bench.space($0), name: $0) }) { Set(hidden.map(bench.space)) }
        model.name = "Ada"
        return model
    }

    /// Up to the QR.
    func showing(_ names: [String] = ["Home", "Work"]) async -> ConnectDeviceModel {
        let model = connect(names)
        await model.start()
        await model.makeCode()
        return model
    }
}

@MainActor
struct DevicesModelTests {
    // MARK: What goes

    @Test func everySpaceOfThePersonGoesExceptThoseKeptFromAgents() async {
        let bench = DevicesBench()
        let model = bench.connect(["Home", "Work", "Diary"], hidden: ["Diary"])
        await model.start()
        #expect(model.step == .choosing && model.asksName)
        #expect(model.chosenSpaces.map(\.name) == ["Home", "Work"])
        #expect(model.notes[bench.bench.space("Diary")] == .isPrivate)
        model.choose(model.spaces[2], true)
        model.choose(model.spaces[0], false)
        #expect(model.chosenSpaces.map(\.name) == ["Work", "Diary"])
        model.name = " "
        #expect(!model.canContinue)
        await bench.bench.clean()
    }

    @Test func aSpaceThatGoesAnotherWayCannotBeChosenAndASharedOneStartsOff() async {
        let bench = DevicesBench()
        bench.client.place = DevicesHost(kind: "server", ready: true, carrier: "c1")
        bench.bench.client.current.carriers = [SyncCarrier(id: "c1", kind: "cloud", url: "https://knode.example.com"), SyncCarrier(id: "c2", kind: "folder", path: "/Volumes/Disk")]
        bench.bench.client.current.spaces = [FakeSync.synced(bench.bench.space("Home"), carrier: "c2"), FakeSync.synced(bench.bench.space("Team"), carrier: "c1", role: "editor")]
        let model = bench.connect(["Home", "Team", "Work"])
        await model.start()
        #expect(!model.asksName)
        #expect(model.notes[bench.bench.space("Home")] == .elsewhere("/Volumes/Disk") && model.notes[bench.bench.space("Team")] == .shared)
        model.choose(model.spaces[0], true)
        #expect(model.chosenSpaces.map(\.name) == ["Work"])
        await model.makeCode()
        // It is ready: nothing is started.
        #expect(bench.client.calls == ["connect Work.knode c1"])
        await bench.bench.clean()
    }

    @Test func aPrivateSpaceIsOneAgentsAreKeptOutOf() {
        func item(_ name: String, isDefault: Bool = false) -> SpaceItem {
            SpaceItem(url: URL(filePath: "/tmp/\(name).knode", directoryHint: .isDirectory), name: name, icon: nil, isDefault: isDefault, isMissing: false, isExample: false)
        }
        let spaces = [item("Memory", isDefault: true), item("Work"), item("Diary")]
        func agent(_ space: String) -> AgentInfo {
            AgentInfo(id: "a1", name: "claude-code", kind: "claude-code", createdAt: 0, keys: [.init(fingerprint: "sha256:0", createdAt: 0, revokedAt: nil)],
                      spaces: [.init(space: "/tmp/\(space).knode", level: .read)])
        }
        #expect(ConnectSources.privateSpaces(spaces, agents: [agent("Work")]) == [spaces[2].url])
        // Without agents nobody was kept out of anything.
        #expect(ConnectSources.privateSpaces(spaces, agents: []).isEmpty)
    }

    // MARK: The way in

    @Test func aDeviceComesInAndThePhraseIsForAfter() async {
        let bench = DevicesBench()
        let model = await bench.showing()
        #expect(bench.client.calls == ["host_start Ada", "connect Home.knode Work.knode c1"])
        guard case .code(let link, let until) = model.step else { Issue.record("\(model.step)"); return }
        #expect(link == FakeDevices.link && until > .now)
        #expect(bench.sync.newPhrase?.phrase == FakeSync.words)

        await model.look()
        guard case .code = model.step else { Issue.record("\(model.step)"); return }
        bench.client.next = bench.client.device(.asking)
        await model.look()
        #expect(model.step == .asking(name: "iPhone de Ada", number: "042917"))
        await model.approve()
        #expect(bench.client.calls.last == "approve p1 042917")
        #expect(model.step == .entering(name: "iPhone de Ada"))
        bench.client.next = bench.client.device(.approved, connected: true)
        await model.look()
        #expect(model.step == .connected(name: "iPhone de Ada"))
        #expect(bench.devices.list?.devices.count == 4)

        // The phrase comes now, and waits in the settings until it is kept.
        #expect(bench.sync.phraseToKeep && model.goOn())
        guard case .phrase = model.step else { Issue.record("\(model.step)"); return }
        model.keptPhrase()
        #expect(!bench.sync.phraseToKeep)
        await model.close()
        #expect(!bench.client.calls.contains { $0.hasPrefix("refuse") })
        await bench.bench.clean()
    }

    @Test func anotherNumberKeepsItOut() async {
        let bench = DevicesBench()
        let model = await bench.showing()
        bench.client.next = bench.client.device(.asking)
        await model.look()
        await model.refuse()
        #expect(model.step == .ended(.refused) && bench.client.calls.last == "refuse p1")
        // What comes late changes nothing, and a new code starts again with the same spaces.
        await model.look()
        #expect(model.step == .ended(.refused))
        await model.makeCode()
        #expect(bench.client.calls.last == "connect Home.knode Work.knode c1")
        guard case .code = model.step else { Issue.record("\(model.step)"); return }
        await bench.bench.clean()
    }

    @Test func aWrongAnswerIsSaidAndCanBeTriedAgain() async {
        let bench = DevicesBench()
        let model = await bench.showing()
        bench.client.next = bench.client.device(.asking)
        await model.look()
        bench.client.failures["approve"] = FakeSync.failure("devices_wrong_number")
        await model.approve()
        #expect(model.errorMessage != nil && model.step == .asking(name: "iPhone de Ada", number: "042917"))
        await model.approve()
        #expect(model.step == .entering(name: "iPhone de Ada"))
        await bench.bench.clean()
    }

    @Test(arguments: [false, true]) func closingTheSheetEndsTheCode(_ asking: Bool) async {
        let bench = DevicesBench()
        let model = await bench.showing()
        if asking {
            bench.client.next = bench.client.device(.asking)
            await model.look()
        }
        await model.close()
        await model.close()
        #expect(bench.client.calls.filter { $0 == "refuse p1" }.count == 1)
        await bench.bench.clean()
    }

    @Test func closingWhileTheCodeIsMadeEndsItToo() async throws {
        let bench = DevicesBench()
        let model = bench.connect()
        await model.start()
        bench.client.holdsConnect = true
        let making = Task { await model.makeCode() }
        while !bench.client.calls.contains(where: { $0.hasPrefix("connect") }) { try await Task.sleep(for: .milliseconds(5)) }
        await model.close()
        bench.client.holdsConnect = false
        await making.value
        #expect(bench.client.calls.last == "refuse p1")
        await bench.bench.clean()
    }

    @Test func closingWhileItGetsReadyLosesNothing() async throws {
        let bench = DevicesBench()
        bench.client.holdsStart = true
        let first = bench.connect()
        await first.start()
        let making = Task { await first.makeCode() }
        while !bench.client.calls.contains("host_start Ada") { try await Task.sleep(for: .milliseconds(5)) }
        #expect(first.step == .preparing)
        await first.close()

        // Another sheet waits for the same start.
        let second = bench.connect()
        await second.start()
        let again = Task { await second.makeCode() }
        try await Task.sleep(for: .milliseconds(30))
        bench.client.holdsStart = false
        await making.value
        await again.value
        #expect(bench.client.calls == ["host_start Ada", "connect Home.knode Work.knode c1"])
        #expect(bench.sync.newPhrase?.phrase == FakeSync.words)
        await bench.bench.clean()
    }

    @Test func aCodeThatExpiresOrFailsSaysSo() async {
        let bench = DevicesBench()
        let model = await bench.showing()
        bench.client.next = bench.client.device(.expired)
        await model.look()
        #expect(model.step == .ended(.expired))
        await model.makeCode()
        var failed = bench.client.device(.failed)
        failed.errorKind = "devices_contested"
        bench.client.next = failed
        await model.look()
        guard case .ended(.failed(let why)) = model.step else { Issue.record("\(model.step)"); return }
        #expect(why.contains("Two devices"))
        // A service that starts again for a moment does not end it.
        await model.makeCode()
        bench.client.failures["connecting"] = .disconnected
        await model.look()
        guard case .code = model.step else { Issue.record("\(model.step)"); return }
        await bench.bench.clean()
    }

    // MARK: After stopping everything

    @Test func thePhraseThatThisMacForgotGoesOnWithTheSameDevices() async {
        let bench = DevicesBench()
        bench.client.opensWith = FakeSync.words
        bench.client.place.ours = true
        let model = await bench.showing()
        #expect(model.step == .phraseNeeded && model.errorMessage == nil && model.canStartAgain)
        await model.enter(phrase: "only three words")
        #expect(model.step == .phraseNeeded && model.errorMessage == SyncFailure.notAPhrase.errorDescription)
        await model.enter(phrase: Array(repeating: "wrong", count: 24).joined(separator: " "))
        #expect(model.step == .phraseNeeded && model.errorMessage != nil)
        await model.enter(phrase: "  \(FakeSync.words.uppercased())\n")
        guard case .code = model.step else { Issue.record("\(model.step)"); return }
        #expect(model.errorMessage == nil && !bench.sync.phraseToKeep)
        #expect(bench.client.calls == ["host_start Ada", "host_start Ada with a phrase", "host_start Ada with a phrase", "connect Home.knode Work.knode c1"])
        await bench.bench.clean()
    }

    @Test func whoLostThePhraseStartsAgain() async {
        let bench = DevicesBench()
        bench.client.opensWith = "lost"
        bench.client.place.ours = true
        let model = await bench.showing()
        // Nothing is deleted before the person says so.
        await model.startAgain()
        #expect(model.step == .phraseNeeded && !bench.client.calls.contains("host_clear"))
        model.lostPhrase()
        #expect(model.step == .startingAgain)
        model.findsPhrase()
        model.lostPhrase()
        bench.client.failures["host_clear"] = FakeSync.failure("devices_host_failed")
        await model.startAgain()
        #expect(model.step == .startingAgain && model.errorMessage != nil && !model.isBusy)
        await model.startAgain()
        guard case .code = model.step else { Issue.record("\(model.step)"); return }
        #expect(bench.client.calls.suffix(3) == ["host_clear", "host_start Ada", "connect Home.knode Work.knode c1"])
        #expect(bench.sync.newPhrase?.phrase == FakeSync.words)
        await bench.bench.clean()
    }

    @Test func aPlaceThatSomethingElseRunsIsNotEmptied() async {
        let bench = DevicesBench()
        bench.client.opensWith = "lost"
        bench.client.place.ours = false
        let model = await bench.showing()
        model.lostPhrase()
        #expect(model.step == .phraseNeeded && !model.canStartAgain)
        await bench.bench.clean()
    }

    // MARK: What is missing

    @Test func onlyTheDefaultSpaceGoesWhenNobodyKnowsWhatAgentsRead() async {
        let bench = DevicesBench()
        let spaces = ["Home", "Diary"].map { DeviceSpace(url: bench.bench.space($0), name: $0, isDefault: $0 == "Home") }
        let model = ConnectDeviceModel(devices: bench.devices, spaces: spaces) { nil }
        await model.start()
        #expect(model.chosenSpaces.map(\.name) == ["Home"] && model.notes == [spaces[1].url: .unknown])
        await bench.bench.clean()
    }

    @Test func anAppThatCannotReadTheAgentsKeepsTheOtherSpacesHere() async throws {
        struct Broken: AgentDirectory {
            var failure: ServiceError
            func agents() throws -> [AgentInfo] { throw failure }
            func setLevel(_ level: GrantLevel, for agent: String, in space: URL) {}
            func revoke(_ agent: String) {}
        }
        for failure in [ServiceError.unavailable(""), FakeSync.failure("damaged")] {
            let bench = DevicesBench()
            let agents = AgentsModel(directory: Broken(failure: failure), command: { KnodeCommand(executable: URL(filePath: "/usr/bin/false")) }, startService: {}, remote: { [] })
            #expect(await ConnectSources.keptFromAgents([], agents: agents) == nil)
            await bench.bench.clean()
        }
    }

    @Test func aNewCodeAfterAFailureShowsWhatGoesFirst() async {
        let bench = DevicesBench()
        bench.client.failures["host"] = FakeSync.failure("devices_host_failed")
        let model = bench.connect(["Home", "Diary"], hidden: ["Diary"])
        await model.start()
        guard case .ended(.failed) = model.step else { Issue.record("\(model.step)"); return }
        bench.client.failures = [:]
        await model.newCode()
        #expect(model.step == .choosing && model.chosenSpaces.map(\.name) == ["Home"] && bench.client.calls.isEmpty)
        // Once they were seen, a new code goes with the same ones.
        model.choose(model.spaces[1], true)
        await model.makeCode()
        bench.client.next = bench.client.device(.expired)
        await model.look()
        await model.newCode()
        #expect(bench.client.calls.last == "connect Home.knode Diary.knode c1")
        await bench.bench.clean()
    }

    @Test func withoutTailscaleItSaysWhatToDoAndLooksAgain() async {
        let bench = DevicesBench()
        bench.client.place.readiness = "tailscale_missing"
        bench.client.place.advice = "Core words."
        let model = bench.connect()
        await model.start()
        #expect(model.step == .blocked(bench.client.place))
        #expect(DevicesText.advice(of: bench.client.place).contains("Tailscale"))
        bench.client.place.readiness = "ready"
        await model.check()
        #expect(model.step == .choosing && model.chosen.count == 2)

        // It goes away while it gets ready.
        bench.client.failures["host_start"] = FakeSync.failure("devices_tailscale_off")
        bench.client.place.readiness = "tailscale_off"
        await model.makeCode()
        #expect(model.step == .blocked(bench.client.place))
        await bench.bench.clean()
    }

    @Test(arguments: ["tailscale_missing", "tailscale_off", "tailscale_old", "no_certificates", "no_program", "no_free_port", "stopped", "local_only", "server_old"])
    func everyReasonHasItsWords(_ readiness: String) {
        let host = DevicesHost(readiness: readiness, advice: "core")
        #expect(host.isBlocked && DevicesText.advice(of: host) != "core")
        #expect(DevicesText.advice(of: DevicesHost(readiness: "from_the_future", advice: "Its words.")) == "Its words.")
    }

    // MARK: The list and stopping

    @Test func devicesAreRenamedAndRemoved() async throws {
        let bench = DevicesBench()
        await bench.devices.load()
        let phone = try #require(bench.devices.list?.devices[1])
        #expect(await bench.devices.rename(phone, to: " Móvil "))
        #expect(bench.devices.list?.devices[1].name == "Móvil")
        await bench.devices.remove(phone)
        #expect(bench.client.calls == ["rename d2 Móvil", "remove d2"] && bench.devices.list?.devices.count == 3)
        #expect(["iPhone de Ada", "iPad", "MacBook Pro", "studio"].map(DevicesText.glyph) == [.phone, .tablet, .laptop, .desktop])
        await bench.bench.clean()
    }

    @Test func stoppingEverythingStopsThisMacAsThePlaceToo() async {
        let bench = DevicesBench()
        _ = await bench.showing()
        #expect(bench.devices.isHost)
        #expect(await bench.sync.stopEverything())
        #expect(bench.client.calls.last == "host_stop" && !bench.devices.isHost && !bench.sync.phraseToKeep)

        // One that sync uses elsewhere is not this Mac's to stop.
        let other = DevicesBench()
        other.client.place = DevicesHost(kind: "server", ready: true, carrier: "c1")
        await other.devices.load()
        #expect(await other.sync.stopEverything())
        #expect(!other.client.calls.contains("host_stop"))
        await bench.bench.clean()
        await other.bench.clean()
    }

    @Test func aSwitchUsesTheWayTheOthersGo() async {
        let bench = DevicesBench(offersCloud: true)
        #expect(bench.sync.usualPlace == nil)
        _ = await bench.showing(["Home"])
        #expect(bench.sync.usualPlace?.id == "c1")
        await bench.bench.clean()
    }

    @Test func thePhraseToKeepIsRememberedBetweenLaunches() throws {
        let name = "devices-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let bench = SyncBench()
        SyncModel(client: bench.client, cloud: bench.sync.cloud, preferences: defaults).newPhrase = .init(phrase: FakeSync.words)
        let next = SyncModel(client: bench.client, cloud: bench.sync.cloud, preferences: defaults)
        #expect(next.phraseToKeep && next.newPhrase == nil)
        next.newPhrase = nil
        #expect(!SyncModel(client: bench.client, cloud: bench.sync.cloud, preferences: defaults).phraseToKeep)
    }

    // MARK: This Mac joins

    @Test func thisMacComesInWithACode() async {
        let bench = DevicesBench()
        var listed: [URL] = []
        bench.sync.didBring = { listed.append($0) }
        let join = JoinDeviceModel(devices: bench.devices)
        join.link = " \(FakeDevices.link)\n"
        await join.join()
        #expect(bench.client.calls == ["join \(FakeDevices.link)"] && join.link.isEmpty)
        #expect(join.step == .asking(server: "mac.example.ts.net:8443", number: "042917"))
        var theirs = bench.client.device(.confirming)
        (theirs.person, theirs.personCode) = ("Ada", "abcd-efgh-ijkl-mnop")
        bench.client.next = theirs
        await join.look()
        #expect(join.step == .confirming(person: "Ada", code: "abcd-efgh-ijkl-mnop"))
        await join.accept()
        #expect(bench.client.calls.last == "accept p0" && join.step == .entering)
        let home = bench.bench.space("Home")
        bench.client.next = bench.client.device(.approved, connected: true, spaces: [.init(id: "s1", space: home.path(percentEncoded: false)), .init(id: "s2", error: "no")])
        await join.look()
        #expect(join.step == .connected(spaces: [home], missing: 1) && listed == [home])
        await join.close()
        #expect(!bench.client.calls.contains { $0.hasPrefix("refuse") })

        let other = JoinDeviceModel(devices: bench.devices)
        other.link = "hello"
        bench.client.failures["join"] = FakeSync.failure("devices_not_a_link")
        await other.join()
        #expect(other.step == .paste && other.link == "hello" && other.errorMessage != nil)
        await other.join()
        await other.close()
        #expect(bench.client.calls.last?.hasPrefix("refuse") == true)
        await bench.bench.clean()
    }

    @Test(arguments: [false, true]) func theNotesOfSomeoneElseDoNotComeIn(_ closes: Bool) async {
        let bench = DevicesBench()
        let join = JoinDeviceModel(devices: bench.devices)
        join.link = FakeDevices.link
        await join.join()
        bench.client.next = bench.client.device(.confirming)
        await join.look()
        #expect(join.step == .confirming(person: "", code: nil))
        if closes { await join.close() } else {
            await join.refuse()
            #expect(join.step == .ended(.notMine))
        }
        #expect(bench.client.calls.last == "refuse p0" && !bench.client.calls.contains { $0.hasPrefix("accept") })
        await bench.bench.clean()
    }

    @Test func aServerThePersonRunsIsTheirsToStop() async {
        let bench = DevicesBench()
        _ = await bench.showing()
        bench.client.failures["host_stop always"] = FakeSync.failure("devices_host_external")
        #expect(await bench.sync.stopEverything())
        #expect(bench.sync.serverGoesOn && !bench.sync.isSetUp && bench.sync.errorMessage == nil)
        await bench.bench.clean()
    }

    // MARK: The QR

    @Test func theQRReadsAsTheLink() throws {
        let image = try #require(QRCode.image(FakeDevices.link, side: 240))
        #expect(image.width >= 380 && image.width <= 480 && image.width == image.height)
        // With the white edge it has on screen.
        let padded = CIImage(cgImage: image).composited(over: CIImage(color: .white).cropped(to: CGRect(x: -32, y: -32, width: image.width + 64, height: image.height + 64)))
        let detector = try #require(CIDetector(ofType: CIDetectorTypeQRCode, context: nil, options: nil))
        #expect((detector.features(in: padded).first as? CIQRCodeFeature)?.messageString == FakeDevices.link)
    }

    @Test func theAnswersOfTheServiceAreRead() throws {
        let host = try ServiceConnection.decoder.decode(DevicesHost.self, from: Data(#"{"kind":"here","ready":false,"readiness":"tailscale_off","advice":"Open it","running":false}"#.utf8))
        #expect(host.isBlocked && !host.isThisMac)
        let now = try ServiceConnection.decoder.decode(ConnectingDevice.self, from: Data(#"{"id":"1","state":"failed","expires_at":5,"connected":false,"error":"no","error_kind":"devices_forged"}"#.utf8))
        #expect(now.state == .failed && now.errorKind == "devices_forged" && now.expiresAt == 5)
        let list = try ServiceConnection.decoder.decode(DeviceList.self, from: Data(#"{"devices":[{"id":"1","name":"Mac","current":true,"created_at":1,"last_seen_at":2,"servers":[{"carrier":"c","id":"1"}]}]}"#.utf8))
        #expect(list.devices.first?.lastSeenAt == 2 && list.silent == nil)
        #expect(DevicesText.left(until: Date(timeIntervalSince1970: 100), now: Date(timeIntervalSince1970: 1)) == "1:39")
    }
}

/// Draws the panes and the sheets of devices and sharing, in both appearances.
@MainActor
struct DevicesScreensTests {
    private struct NoAgents: AgentDirectory {
        func agents() -> [AgentInfo] { [] }
        func setLevel(_ level: GrantLevel, for agent: String, in space: URL) {}
        func revoke(_ agent: String) {}
    }

    private func item(_ bench: DevicesBench, _ name: String) -> SpaceItem {
        SpaceItem(url: bench.bench.space(name), name: name, icon: nil, isDefault: false, isMissing: false, isExample: false)
    }

    private func pane(_ name: String, height: CGFloat = 760, _ content: some View) throws {
        try Screens.render("devices-\(name)", width: 660, height: height) {
            content.environment(AgentsModel(directory: NoAgents(), command: { KnodeCommand(executable: URL(filePath: "/usr/bin/false")) }, startService: {}, remote: { [] }))
        }
    }

    private func sheet(_ name: String, height: CGFloat = 420, _ content: some View) throws {
        try Screens.render("devices-\(name)", width: 640, height: height) { KSheetSurface(width: 540) { content } }
    }

    @Test func theDevicesPane() async throws {
        let bench = DevicesBench()
        await bench.sync.refresh()
        await bench.devices.checkHost()
        let spaces = ["Home", "Work", "Diary"].map { item(bench, $0) }
        try pane("pane-start", DevicesPane(devices: bench.devices, spaces: spaces))
        bench.client.place.readiness = "tailscale_missing"
        await bench.devices.checkHost()
        try pane("pane-blocked", DevicesPane(devices: bench.devices, spaces: spaces))
        bench.client.place.readiness = "ready"
        _ = await bench.showing()
        bench.bench.client.current.code = "abcd-efgh-ijkl-mnop"
        bench.bench.client.teams["Home.knode"] = FakeSync.team()
        bench.bench.client.shared = [SharedNote(id: "s1", carrier: "c1", title: "Plan", createdAt: 1_790_000_000, expiresAt: 1_800_000_000)]
        await bench.sync.loadDetails()
        await bench.devices.load()
        try pane("pane-all", height: 1500, DevicesPane(devices: bench.devices, spaces: spaces, showsAdvanced: true))
        try pane("sharing", height: 1250, SharingPane(sync: bench.sync, spaces: spaces))
        await bench.bench.clean()
        let empty = DevicesBench()
        await empty.sync.refresh()
        try pane("sharing-empty", height: 560, SharingPane(sync: empty.sync, spaces: spaces))
    }

    @Test func theSheets() async throws {
        let bench = DevicesBench()
        let model = bench.connect(["Home", "Work", "Diary"], hidden: ["Diary"])
        await model.start()
        try sheet("1-choose", height: 520, ConnectDeviceSheet(connect: model, close: {}))
        for ours in [true, false] {
            let again = DevicesBench()
            again.client.opensWith = "lost"
            again.client.place.ours = ours
            let forgot = await again.showing()
            try sheet("phrase-needed\(ours ? "" : "-external")", height: 400, ConnectDeviceSheet(connect: forgot, close: {}))
            forgot.lostPhrase()
            if ours { try sheet("start-again", height: 340, ConnectDeviceSheet(connect: forgot, close: {})) }
            await again.bench.clean()
        }
        bench.client.holdsStart = true
        let making = Task { await model.makeCode() }
        while model.step != .preparing { try await Task.sleep(for: .milliseconds(5)) }
        // Drawing a sheet and letting it go closes it, so each state is drawn from its own model.
        bench.client.holdsStart = false
        await making.value

        for (name, height) in [("2-ready", 340.0), ("3-code", 560), ("4-number", 360), ("5-connected", 420), ("6-phrase", 520), ("7-expired", 260), ("8-blocked", 320)] {
            let bench = DevicesBench()
            let model = bench.connect()
            await model.start()
            bench.client.holdsStart = name == "2-ready"
            let making = Task { await model.makeCode() }
            if name == "2-ready" { while model.step != .preparing { try await Task.sleep(for: .milliseconds(5)) } } else { await making.value }
            switch name {
            case "4-number": bench.client.next = bench.client.device(.asking)
            case "5-connected", "6-phrase": bench.client.next = bench.client.device(.approved, connected: true)
            case "7-expired": bench.client.next = bench.client.device(.expired)
            case "8-blocked":
                bench.client.place = DevicesHost(readiness: "tailscale_missing")
                await model.check()
            default: break
            }
            await model.look()
            if name == "6-phrase" { #expect(model.goOn()) }
            try sheet(name, height: height, ConnectDeviceSheet(connect: model, close: {}))
            bench.client.holdsStart = false
            await making.value
            await bench.bench.clean()
        }

        let join = JoinDeviceModel(devices: bench.devices)
        try sheet("join-1", height: 300, JoinDeviceSheet(join: join, close: {}))
        let asking = JoinDeviceModel(devices: bench.devices)
        asking.link = FakeDevices.link
        await asking.join()
        try sheet("join-2", height: 340, JoinDeviceSheet(join: asking, close: {}))
        let confirming = JoinDeviceModel(devices: bench.devices)
        confirming.link = FakeDevices.link
        await confirming.join()
        var theirs = bench.client.device(.confirming)
        (theirs.person, theirs.personCode) = ("Ada", "abcd-efgh-ijkl-mnop")
        bench.client.next = theirs
        await confirming.look()
        try sheet("join-4-whose", height: 340, JoinDeviceSheet(join: confirming, close: {}))
        let done = JoinDeviceModel(devices: bench.devices)
        done.link = FakeDevices.link
        await done.join()
        bench.client.next = bench.client.device(.approved, connected: true, spaces: [.init(id: "s1", space: bench.bench.space("Home").path(percentEncoded: false)), .init(id: "s2", error: "no")])
        await done.look()
        try sheet("join-3", height: 380, JoinDeviceSheet(join: done, close: {}))
        await bench.bench.clean()
    }
}
