import Foundation
import KnodeCore
import Synchronization
import Testing
@testable import Knode

/// Another device that says yes, no or nothing, when a test wants.
final class FakeConnection: DeviceConnectionProtocol, Sendable {
    private let answer = Mutex<Result<ConnectedPerson, KnodeError>?>(nil)
    let isCancelled = Mutex(false)

    func says(_ answer: Result<ConnectedPerson, KnodeError>) { self.answer.withLock { $0 = answer } }
    func number() -> String { "042917" }
    func host() -> String { "mac.tail1.ts.net" }
    func expiresAt() -> Int64 { 4_000_000_000 }
    func cancel() { isCancelled.withLock { $0 = true } }
    func wait() throws -> ConnectedPerson {
        while true {
            if let answer = answer.withLock({ $0 }) { return try answer.get() }
            if isCancelled.withLock({ $0 }) { throw KnodeError.Sync(code: "devices_cancelled", message: "") }
            Thread.sleep(forTimeInterval: 0.01)
        }
    }
}

private final class Seen: Sendable { let all = Mutex<[String]>([]) }

/// Connecting with the code of the Mac, with a server and a Mac that say what the test wants.
@MainActor
@Suite(.serialized)
struct DevicesTests {
    private static let code = "knode://pair#v1.code"
    private static let phrase = newRecoveryPhrase()
    private let fake = FakeSync()
    private let connection = FakeConnection()
    private let secrets = MemorySecrets()

    init() {
        fake.set { $0.hasAccount = true; $0.spaces = [Self.carried("G", "Garden"), Self.carried("W", "Work"), Self.carried("X", "Not chosen")] }
        ConnectFlow.pause = .milliseconds(20)
    }

    private static func carried(_ id: String, _ name: String) -> CarriedSpace { CarriedSpace(id: id, name: name, role: "owner", waiting: false, refused: false) }

    private func person(_ spaces: [String] = ["G", "W"], phrase: String = phrase) -> ConnectedPerson {
        ConnectedPerson(phrase: phrase, name: "Ada", server: "https://mac.tail1.ts.net", spaces: spaces)
    }

    private func services() -> SyncServices {
        var services = SyncServices.fake(fake, secrets: secrets)
        let connection = connection
        services.readCode = { code in
            guard code.contains("v1.") else { throw KnodeError.Sync(code: code.contains("v2.") ? "devices_newer" : "devices_not_a_link", message: "") }
            return DeviceCode(server: "https://mac.tail1.ts.net", host: "mac.tail1.ts.net", account: "abcdefghijklmnopqrstuvwxyz")
        }
        services.connect = { _, _, phrase in
            if phrase == "someone else" { throw KnodeError.Sync(code: "devices_other_account", message: "") }
            return connection
        }
        return services
    }

    private func start(_ test: borrowing TestLibrary, _ services: SyncServices) async throws -> (AppModel, ConnectFlow) {
        test.library.settings.welcomed = true
        let app = try await AppModel.start(library: test.library, services: services)
        await app.sync.becomeActive()
        return (app, ConnectFlow(app: app))
    }

    @Test func theNumberIsComparedAndTheChosenSpacesCome() async throws {
        let test = try TestLibrary()
        let (app, flow) = try await start(test, services())
        app.library.settings.person = ""
        flow.read(Self.code, asks: true)
        #expect(flow.step == .confirm(host: "mac.tail1.ts.net"))
        #expect(app.sync.phrase == nil)
        flow.goOn()
        await eventually("the number") { flow.step == .compare(number: "042917") }
        #expect(!app.sync.isOn)
        connection.says(.success(person()))
        // Whose notes they are comes first, and nothing is kept until then.
        await eventually("whose") { flow.step == .who(name: "Ada", code: "abcd-efgh-ijkl-mnop") }
        #expect(secrets.names.isEmpty && fake.calls.isEmpty && !flow.isIn)
        flow.itIsMe()
        await eventually("both came") { flow.step == .joined && flow.isDone }
        #expect(flow.name == "Ada" && flow.here == ["G", "W"] && flow.coming.map(\.name) == ["Garden", "Work"])
        #expect(app.sync.servers.map(\.address) == ["https://mac.tail1.ts.net"])
        #expect(app.sync.phrase == Self.phrase)
        #expect(!app.sync.phraseUnseen)
        #expect(!fake.calls.contains { $0.hasPrefix("register") } && !fake.calls.contains("bring X"))
        #expect(app.library.settings.person == "Ada")
        // The last of the screen: nothing it did is undone.
        flow.close()
        #expect(flow.step == .joined && app.sync.isOn)
    }

    /// As the Mac and the terminal show it.
    @Test func theCodeOfAnAccountIsTheOneOfTheCore() {
        #expect(ConnectFlow.groups(of: "abcdefghijklmnopqrstuvwxyz") == "abcd-efgh-ijkl-mnop")
        #expect(ConnectFlow.groups(of: "abcdef") == "abcd-ef" && ConnectFlow.groups(of: "") == "")
    }

    @Test func nothingIsAskedByOpeningALink() async throws {
        let test = try TestLibrary()
        let (app, _) = try await start(test, services())
        app.sheet = .settings
        await app.open(try #require(URL(string: Self.code)))
        #expect(app.sheet == .connect && app.pairing == Self.code)
        #expect(!app.sync.isOn && fake.calls.isEmpty)
        // The first run stays, and asks there.
        app.sheet = .welcome
        await app.open(try #require(URL(string: Self.code)))
        #expect(app.sheet == .welcome && app.pairing == Self.code)
        #expect(!"\(app.sheet as Any)".contains("v1."))
    }

    @Test func noAndTooLateAreSaidAndANewCodeStartsAgain() async throws {
        let test = try TestLibrary()
        let (app, flow) = try await start(test, services())
        for why in ["refused", "expired", "contested", "forged", "bad_answer"] {
            flow.read(Self.code, asks: false)
            connection.says(.failure(.Sync(code: "devices_\(why)", message: "in English")))
            await eventually("it is said") { flow.step == .failed(SyncProblem("devices_\(why)", "in English")) }
            #expect(!SyncProblem("devices_\(why)", "in English").localizedDescription.contains("in English"))
            #expect(!flow.canTryAgain)
            flow.tryAgain()
            #expect(flow.step == .scan)
        }
        flow.read("hello", asks: true)
        #expect(flow.step == .failed(SyncProblem("devices_not_a_link")))
        #expect(!flow.isCode("https://example.com") && flow.isCode("knode://pair#v2.x"))
        #expect(!app.sync.isOn && secrets.names.isEmpty)
    }

    @Test func cancellingThrowsTheAnswerAway() async throws {
        let test = try TestLibrary()
        let (app, flow) = try await start(test, services())
        flow.read(Self.code, asks: false)
        await eventually("the number") { flow.step == .compare(number: "042917") }
        flow.cancel()
        #expect(flow.step == .scan && connection.isCancelled.withLock { $0 })
        connection.says(.success(person()))
        try await Task.sleep(for: .milliseconds(100))
        #expect(flow.step == .scan && !app.sync.isOn && secrets.names.isEmpty)
    }

    @Test func sayingThatItIsNotThemChangesNothing() async throws {
        let test = try TestLibrary()
        let (app, flow) = try await start(test, services())
        connection.says(.success(person()))
        // No, or closing the screen.
        for no in [flow.cancel, flow.close] {
            flow.read(Self.code, asks: false)
            await eventually("whose") { flow.step == .who(name: "Ada", code: "abcd-efgh-ijkl-mnop") }
            no()
            #expect(flow.step == .scan && !flow.canTryAgain)
            flow.itIsMe()
        }
        try await Task.sleep(for: .milliseconds(50))
        #expect(flow.step == .scan && !app.sync.isOn)
        #expect(secrets.names == [])
        #expect(fake.calls == [])
    }

    @Test func whoIsThatPersonAlreadyIsNotAsked() async throws {
        let test = try TestLibrary()
        let (app, flow) = try await start(test, services())
        _ = try await app.sync.join(person([]))
        connection.says(.success(person([])))
        flow.read(Self.code, asks: false)
        await eventually("in") { flow.step == .joined }
        #expect(app.sync.servers.count == 1)
    }

    @Test func aSpaceThatIsHereAlreadySyncsAgainAndIsNotMadeTwice() async throws {
        let test = try TestLibrary()
        let (app, flow) = try await start(test, services())
        let mine = app.space
        fake.set { $0.spaces = [Self.carried(mine.id, "Garden")] }
        // Used here before, and disconnected.
        let carrier = try await app.sync.join(person([]))
        try await app.sync.turnOn(mine.id, through: carrier)
        try await app.sync.remove(carrier)
        #expect(app.sync.status(of: mine.id) == .localOnly)
        fake.set { $0.calls = [] }
        connection.says(.success(person([mine.id])))
        flow.read(Self.code, asks: false)
        await eventually("it syncs") { flow.here == [mine.id] }
        #expect(app.sync.carrier(of: mine.id) != nil && app.spaces.map(\.id) == [mine.id])
        #expect(fake.calls.contains("add") && !fake.calls.contains { $0.hasPrefix("bring") })
        // And one it was taken out of.
        fake.set { $0.fails["sync"] = .Sync(code: "gone", message: "") }
        await app.sync.sync(mine.id)
        #expect(app.sync.status(of: mine.id) == .over(deleted: false))
        fake.set { $0.fails = [:]; $0.calls = [] }
        try await app.sync.bringChosen(mine.id, from: app.sync.servers[0])
        #expect(fake.calls.contains("add") && app.spaces.count == 1)
        if case .upToDate = app.sync.status(of: mine.id) {} else { Issue.record("it doesn't sync") }
    }

    @Test func someoneElsesCodeChangesNothing() async throws {
        let test = try TestLibrary()
        try secrets.write("someone else", as: "phrase")
        let (app, flow) = try await start(test, services())
        flow.read(Self.code, asks: false)
        await eventually("it is said") { flow.step == .failed(SyncProblem("devices_other_account")) }
        #expect(app.sync.phrase == "someone else" && !app.sync.isOn)
        // Nor if the core let it through.
        await #expect(throws: SyncProblem("devices_other_account")) { _ = try await app.sync.join(person()) }
        #expect(app.sync.phrase == "someone else" && !app.sync.isOn && fake.calls.isEmpty)
    }

    @Test func aMacThatDoesNotAnswerSaysWhatToLookAt() async throws {
        let test = try TestLibrary()
        var services = services()
        let isAway = Atomic(true), connection = connection
        services.connect = { _, _, _ in
            if isAway.load(ordering: .relaxed) { throw KnodeError.SyncOffline(message: "") }
            return connection
        }
        let (app, flow) = try await start(test, services)
        flow.read(Self.code, asks: false)
        await eventually("it is said") { flow.step == .failed(.macAway("mac.tail1.ts.net")) }
        #expect(SyncProblem.macAway("mac.tail1.ts.net").localizedDescription.contains("Tailscale"))
        #expect(!SyncProblem.macAway("192.168.1.4").localizedDescription.contains("Tailscale"))
        #expect(SyncProblem.macAway(SyncCarrierInfo(id: "", kind: .server("http://127.0.0.1:4747"))) != nil)
        #expect(SyncProblem.macAway(SyncCarrierInfo(id: "", kind: .server("https://notes.example.com"))) == nil)
        // The code is still good. And it was approved, but the server went away before joining: the
        // answer comes once and is not lost.
        isAway.store(false, ordering: .relaxed)
        fake.set { $0.fails["myName"] = .SyncOffline(message: "") }
        connection.says(.success(person(["G"])))
        flow.tryAgain()
        await eventually("whose") { flow.step == .who(name: "Ada", code: "abcd-efgh-ijkl-mnop") }
        flow.itIsMe()
        await eventually("it is said") { flow.isIn && flow.step == .failed(.macAway("mac.tail1.ts.net")) }
        fake.set { $0.fails = [:] }
        await flow.comeBack()
        await eventually("it came") { flow.here == ["G"] }
        #expect(app.sync.servers.count == 1)
    }

    @Test func aSpaceThatFailsIsSaidAndTriedAgain() async throws {
        let test = try TestLibrary()
        let (_, flow) = try await start(test, services())
        fake.set { $0.spaces.removeAll { $0.id == "W" } }
        connection.says(.success(person()))
        flow.read(Self.code, asks: false)
        await eventually("whose") { flow.step == .who(name: "Ada", code: "abcd-efgh-ijkl-mnop") }
        flow.itIsMe()
        await eventually("one came and one did not") { flow.isDone && flow.step == .joined }
        #expect(flow.here == ["G"])
        #expect(flow.coming.last?.state == .failed(SyncProblem("devices_no_space")))
        fake.set { $0.spaces.append(Self.carried("W", "Work")) }
        await flow.bring()
        #expect(flow.here == ["G", "W"] && flow.coming.last?.name == "Work")
        #expect(fake.calls.filter { $0 == "bring G" }.count == 1)
    }

    /// Brings with a download that lasts until the fake says so.
    private func bringSlowly(_ test: borrowing TestLibrary, _ work: FakeContinuedWork) async throws -> (AppModel, ConnectFlow) {
        var services = services()
        services.continuedWork = { work }
        SyncCenter.look = .milliseconds(10)
        let (app, flow) = try await start(test, services)
        // One of this device: those the fake makes have another id, and never sync.
        let mine = app.space
        fake.set { $0.spaces = [Self.carried(mine.id, "Garden")]; $0.isSlow = true; $0.progress = SyncProgress(received: 1_000_000, expected: 4_000_000) }
        connection.says(.success(person([mine.id])))
        flow.read(Self.code, asks: false)
        await eventually("whose") { flow.step == .who(name: "Ada", code: "abcd-efgh-ijkl-mnop") }
        flow.itIsMe()
        await eventually("it says how far it is") { app.sync.progress[mine.id]?.fraction == 0.25 && app.keepsGoing == work.isQuick }
        return (app, flow)
    }

    @Test func aDownloadGoesOnWithTheDeviceLocked() async throws {
        let test = try TestLibrary(), work = FakeContinuedWork()
        let (app, flow) = try await bringSlowly(test, work)
        #expect(abs(flow.fraction - 0.2375) < 0.001)
        app.enterBackground()
        try await Task.sleep(for: .milliseconds(800))
        #expect(app.sync.status(of: app.space.id) == .syncing && flow.here.isEmpty && work.told.contains { $0 > 0 })
        fake.set { $0.isSlow = false }
        await eventually("it came") { flow.here == [app.space.id] && work.finished == true }
        // And then nothing is open, as when the app leaves the screen with nothing to do.
        await eventually("it closed") { openFiles(under: test.library.folder.deletingLastPathComponent()).isEmpty }
        #expect(app.sync.progress.isEmpty && !app.keepsGoing)
        await app.becomeActive()
    }

    @Test func iOSThatSaysYesTooLateLeavesNothingOpen() async throws {
        let test = try TestLibrary(), work = FakeContinuedWork()
        work.isQuick = false
        let (app, flow) = try await bringSlowly(test, work)
        app.enterBackground()
        work.grant()
        #expect(!work.isGranted)
        await eventually("it closed") { flow.isDone && openFiles(under: test.library.folder.deletingLastPathComponent()).isEmpty }
        fake.set { $0.isSlow = false }
        await app.becomeActive()
        await flow.comeBack()
        await eventually("it came") { flow.here == [app.space.id] }
    }

    @Test func aRecordingOfTheWatchThatRunsOutOfTimeStopsNoDownload() async throws {
        let test = try TestLibrary(), work = FakeContinuedWork()
        let (app, flow) = try await bringSlowly(test, work)
        app.enterBackground()
        await app.outOfTimeForWatch()
        #expect(app.sync.status(of: app.space.id) == .syncing)
        fake.set { $0.isSlow = false }
        await eventually("it came") { flow.here == [app.space.id] && work.finished == true }
        await app.becomeActive()
    }

    @Test func aDownloadThatIOSStopsLetsGoAndComesBack() async throws {
        let test = try TestLibrary(), work = FakeContinuedWork()
        let (app, flow) = try await bringSlowly(test, work)
        app.enterBackground()
        try await Task.sleep(for: .milliseconds(200))
        await work.expire()
        #expect(openFiles(under: test.library.folder.deletingLastPathComponent()).isEmpty)
        await eventually("it stopped") { flow.isDone && work.finished == false }
        #expect(flow.here.isEmpty)
        fake.set { $0.isSlow = false }
        await app.becomeActive()
        await flow.comeBack()
        await eventually("it came") { flow.here == [app.space.id] }
    }

    @Test func aDownloadStoppedFromTheLockScreenGoesOnWithTheAppInFront() async throws {
        let test = try TestLibrary(), work = FakeContinuedWork()
        let (app, flow) = try await bringSlowly(test, work)
        await work.expire()
        #expect(app.sync.status(of: app.space.id) == .syncing && !app.keepsGoing)
        fake.set { $0.isSlow = false }
        await eventually("it came") { flow.here == [app.space.id] }
    }

    @Test func aRemovedDeviceComesBackWithItsSpaces() async throws {
        let test = try TestLibrary()
        var services = services()
        let (fake, fresh, devices) = (fake, FakeSync(), Seen())
        fresh.set { $0.hasAccount = true }
        services.server = { _, _, _, device, _ in
            devices.all.withLock { $0.append(device) }
            return devices.all.withLock { $0.first } == device ? fake : fresh
        }
        let (app, _) = try await start(test, services)
        let carrier = try await app.sync.join(person([]))
        let mine = app.space.id
        try await app.sync.turnOn(mine, through: carrier)
        fake.set { $0.fails["myName"] = .Sync(code: "signed_out", message: "") }
        let again = try await app.sync.join(person([]))
        #expect(again == carrier && app.sync.servers.count == 1 && app.sync.carrier(of: mine) == carrier)
        #expect(try secrets.read("device-\(carrier.id)") == devices.all.withLock { $0.last } && devices.all.withLock { Set($0).count } == 2)
        await eventually("its spaces go on") { fresh.calls.contains("sync") }
    }

    @Test func devicesAreRenamedAndRemoved() async throws {
        let test = try TestLibrary()
        let (app, _) = try await start(test, services())
        let carrier = try await app.sync.join(person([]))
        fake.set { $0.devices = [SyncDevice(id: "d1", name: "Mac", createdAt: 0, lastSeenAt: 0, current: false)] }
        #expect(try await app.sync.devices(on: carrier).map(\.name) == ["Mac"])
        try await app.sync.renameDevice("d1", to: "Studio", on: carrier)
        try await app.sync.signOut("d1", on: carrier)
        #expect(fake.calls.suffix(2) == ["renameDevice d1 Studio", "signOut d1"])
    }
}
