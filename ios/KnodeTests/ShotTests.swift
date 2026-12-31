import AVFoundation
import KnodeCloudMirrorTesting
import KnodeCore
import SwiftUI
import Testing
@testable import Knode

/// Pictures of every screen of sync, to look at them: `TEST_RUNNER_KNODE_SHOTS=<folder>`, with
/// `-testLanguage es` for Spanish. They check nothing.
@MainActor
@Suite(.serialized, .enabled(if: ProcessInfo.processInfo.environment["KNODE_SHOTS"] != nil))
struct ShotTests {
    private let folder = URL(filePath: ProcessInfo.processInfo.environment["KNODE_SHOTS"] ?? "/tmp", directoryHint: .isDirectory)
    private let language = Locale.current.language.languageCode?.identifier ?? "en"

    private func shoot(_ name: String, _ app: AppModel, styles: [UIUserInterfaceStyle] = [.light, .dark], size: DynamicTypeSize = .large, _ view: some SwiftUI.View) async throws {
        let scene = try #require(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        for style in styles {
            let window = UIWindow(windowScene: scene)
            window.overrideUserInterfaceStyle = style
            window.rootViewController = UIHostingController(rootView: view.environment(app).knodeStyle().dynamicTypeSize(size))
            window.makeKeyAndVisible()
            try await Task.sleep(for: .seconds(1.2))
            let image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in window.drawHierarchy(in: window.bounds, afterScreenUpdates: true) }
            let small = image.preparingThumbnail(of: CGSize(width: image.size.width * 1.5, height: image.size.height * 1.5)) ?? image
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try small.pngData()?.write(to: folder.appending(path: "\(name)-\(language)-\(style == .dark ? "dark" : "light").png"))
            window.isHidden = true
        }
    }

    private static let people = [
        TeamPerson(account: "me", name: "Ada", code: "abcd-efgh-ijkl-mnop", knownAs: nil, role: "owner", waiting: false, you: true),
        TeamPerson(account: "grace", name: "Grace", code: "q2wr-t5yu-i7op-as3d", knownAs: nil, role: "editor", waiting: false, you: false),
        TeamPerson(account: "alan", name: "Alan", code: "zx4c-vb6n-m2qw-er7t", knownAs: nil, role: "reader", waiting: false, you: false),
        TeamPerson(account: "joan", name: "Joan", code: "p3lk-j4hg-f5ds-a6mn", knownAs: "Grace", role: "editor", waiting: true, you: false),
    ]

    @Test func transcripts() async throws {
        let test = try TestLibrary()
        test.library.settings.welcomed = true
        test.library.settings.recordingConsent = true
        let app = try await AppModel.start(library: test.library)
        try await shoot("40-transcripts", app, NavigationStack { TranscriptsView() })
        try await shoot("40-transcripts-large-text", app, styles: [.light], size: .accessibility5, NavigationStack { TranscriptsView() })
        try await shoot("41-record", app, RecordView())
        try await shoot("41-record-large-text", app, styles: [.light], size: .accessibility2, RecordView())
    }

    /// Where a note goes, with projects in projects.
    @Test func movingANote() async throws {
        let test = try TestLibrary()
        test.library.settings.welcomed = true
        let app = try await AppModel.start(library: test.library)
        let (house, garden) = (try await app.store.createProject(named: "House"), try await app.store.createProject(named: "Garden"))
        try await app.store.move(garden.id, to: [house.id])
        let note = try await app.store.create(title: "Plums", body: "")
        try await app.store.move(note.id, to: [garden.id])
        try await shoot("10-choose", app, MoveToProjectView(note: NoteToMove(id: note.id, title: note.title)))
        try await shoot("10-choose-large-text", app, styles: [.light], size: .accessibility5, MoveToProjectView(note: NoteToMove(id: note.id, title: note.title)))
    }

    /// A note while a file comes, and what is said of one that does not.
    @Test func addingFiles() async throws {
        let test = try TestLibrary()
        test.library.settings.welcomed = true
        let app = try await AppModel.start(library: test.library)
        let made = try await app.store.create(title: "Weekend in Lisbon", body: "- [ ] Miradouro da Graça at sunset")
        for size in [DynamicTypeSize.large, .accessibility5] {
            let note = NoteModel(route: .note(made.id), app: app)
            await note.load()
            note.isEditing = true
            let (wait, come) = AsyncStream.makeStream(of: Void.self)
            let adding = Task {
                await note.attach([FileToAdd(name: "sunset.mov") { for await _ in wait {}; throw FileProblem.unread }, FileToAdd(name: nil) { throw FileProblem.unread }])
            }
            let name = size == .large ? "14-adding" : "14-adding-large-text"
            try await shoot(name, app, size: size, NavigationStack { NoteEditor(note: note, editor: EditorController()).background { Color.kBackground.ignoresSafeArea() } })
            come.finish()
            _ = await adding.value
            let failed = size == .large ? "14-failed" : "14-failed-large-text"
            try await shoot(failed, app, styles: [.light], size: size, Color.kBackground.errorAlert(app))
            app.error = nil
        }
    }

    /// While it records, with the microphone of the Mac.
    @Test func recording() async throws {
        let test = try TestLibrary()
        test.library.settings.welcomed = true
        test.library.settings.recordingConsent = true
        let app = try await AppModel.start(library: test.library)
        try await app.recorder.start(.meeting, title: "Weekly", in: app.space, project: nil)
        try await shoot("42-recording", app, RecordView())
        try await shoot("42-recording-large-text", app, styles: [.light], size: .accessibility3, RecordView())
        try await shoot("43-recording-bar", app, RootView())
        NotificationCenter.default.post(name: AVAudioSession.interruptionNotification, object: nil, userInfo: [AVAudioSessionInterruptionTypeKey: AVAudioSession.InterruptionType.began.rawValue])
        try await Task.sleep(for: .milliseconds(200))
        try await shoot("44-interrupted", app, RecordView())
        try await shoot("45-interrupted-bar", app, styles: [.light], size: .accessibility2, RootView())
        app.recorder.discard()
    }

    @Test func screens() async throws {
        let test = try TestLibrary()
        test.library.settings.welcomed = true
        let fake = FakeSync()
        var services = SyncServices.fake(fake)
        services.readLink = { link in
            guard link.contains("#") else { throw KnodeError.Sync(code: "bad_link", message: "") }
            return TeamInviteLink(server: link.contains("other") ? "https://other.example.com" : "https://notes.example.com", code: "abc")
        }
        let shared = MemorySecrets()
        services.sharedPhrase = shared
        let cloud = MemoryCloud()
        let store = MemoryStore(cloud)
        services.mirror = SyncServices.iCloud(cloud, store: store, shared: shared).mirror
        var bare = services
        bare.sharedPhrase = nil
        let none = try TestLibrary()
        none.library.settings.welcomed = true
        let empty = try await AppModel.start(library: none.library, services: bare)
        try await shoot("01-sync-off", empty, SpaceSheet { DevicesScreen() })
        try await shoot("02-space-off", empty, NavigationStack { SpaceSyncScreen(space: empty.space) })
        try await shoot("03-invite-needs-server", empty, NavigationStack { InviteView(space: empty.space) })
        try await shoot("04-server-setup", empty, ServerSetupView())

        let app = try await AppModel.start(library: test.library, services: services)
        try await DemoNotes.fill(app)
        app.reloadSpaces()
        _ = await app.createSpace(named: "Recipes", icon: "📚")
        let recipes = app.space
        await app.open(try #require(app.spaces.first { $0.name == "Garden" }))
        let garden = app.space
        _ = try await app.store.create(title: "Plums", body: "Pick them in July, before the birds do.")
        try await shoot("05-icloud-intro", app, ICloudIntro(space: garden))
        try await app.sync.setUpICloud()
        await app.sync.becomeActive()
        try await app.sync.turnOn(recipes.id, through: #require(app.sync.iCloud))
        try await app.sync.setUpServer("notes.example.com", name: "Ada")
        try await app.sync.turnOn(garden.id, through: app.sync.servers[0])
        let server = app.sync.servers[0]
        fake.set {
            $0.people = Self.people
            $0.report = FakeSync.report(missingFiles: 2, peopleWaiting: 1)
            $0.invites = [TeamInvite(id: "i1", role: "reader", createdBy: "me", expiresAt: Int64(Date().timeIntervalSince1970) + 500_000)]
            $0.devices = [SyncDevice(id: "d1", name: "iPhone", createdAt: 1, lastSeenAt: 1, current: true), SyncDevice(id: "d2", name: "Old iPad", createdAt: 1, lastSeenAt: Int64(Date().timeIntervalSince1970) - 900_000, current: false)]
            $0.links = [NoteLink(id: "l1", createdAt: 1, expiresAt: Int64(Date().timeIntervalSince1970) + 90_000), NoteLink(id: "l2", createdAt: 1, expiresAt: nil)]
            $0.spaces = [
                CarriedSpace(id: garden.id, name: "Garden", role: "owner", waiting: false, refused: false),
                CarriedSpace(id: "S1", name: "Engine club", role: "editor", waiting: false, refused: false),
                CarriedSpace(id: "S2", name: "", role: "", waiting: true, refused: false), CarriedSpace(id: "S3", name: "", role: "", waiting: false, refused: true),
            ]
        }
        await app.sync.refresh(server.id)
        await app.sync.sync(garden.id)
        try await shoot("06-sync-on", app, SpaceSheet { DevicesScreen() })
        try await shoot("06-sync-on-large-text", app, styles: [.light], size: .accessibility2, SpaceSheet { DevicesScreen() })
        try await shoot("07-space-on-server", app, NavigationStack { SpaceSyncScreen(space: garden) })
        try await shoot("08-space-on-icloud", app, NavigationStack { SpaceSyncScreen(space: recipes) })
        try await shoot("09-invite-from-icloud", app, NavigationStack { InviteView(space: recipes) })
        try await shoot("10-people", app, NavigationStack { PeopleScreen(space: garden) })
        try await shoot("11-person", app, NavigationStack { PersonScreen(space: garden, person: Self.people[1], mine: .owner, people: Self.people) })
        try await shoot("12-person-waiting", app, NavigationStack { PersonScreen(space: garden, person: Self.people[3], mine: .owner, people: Self.people) })
        try await shoot("13-compare", app, CompareView(person: Self.people[3]) {})
        try await shoot("14-invite", app, NavigationStack { InviteView(space: garden) })
        let made = try await app.sync.invite(to: garden.id, as: .editor, days: 7)
        try await shoot("15-invite-link", app, NavigationStack { InviteView(space: garden, made: made) })
        try await shoot("16-phrase", app, PhraseView())
        try await shoot("16-phrase-first", app, NavigationStack { PhraseForm(isFirst: true) {} })
        try await shoot("17-server", app, NavigationStack { CarrierScreen(carrier: server) })
        try await shoot("18-icloud", app, NavigationStack { CarrierScreen(carrier: app.sync.iCloud!) })
        try await shoot("19-note-links", app, NavigationStack { NoteLinksScreen(carrier: server) })
        let note = try #require(try await app.store.recent().first?.node)
        try await shoot("20-new-link", app, NewLinkView(note: try await app.store.node(note.id)))
        try await shoot("20-new-space-link", app, NewSpaceLinkView(space: garden))
        fake.set { $0.storage = CloudStorage(space: 740_000_000, yours: 700_000_000, countsForYou: true, used: 940_000_000, limit: 1_000_000_000, almostFull: true) }
        try await shoot("20-space-almost-full", app, NavigationStack { SpaceSyncScreen(space: garden) })
        try await shoot("21-invitation-paste", app, OpenInvitationView())
        try await shoot("22-invitation-known", app, NavigationStack { OpenInvitationForm(invitation: .known(FakeSync.invited)) })
        try await shoot("23-invitation-new-server", app, NavigationStack { OpenInvitationForm(invitation: .newServer(name: "other.example.com", address: "https://other.example.com")) })
        try await shoot("24-invitation-accepted", app, NavigationStack { OpenInvitationForm(isAccepted: true) })
        try await shoot("25-notes-someone-waits", app, RootView())

        let change = try #require(try await app.store.lastChange(of: note.id))
        fake.set { $0.authors = [ChangeAuthor(change: change, account: "grace", name: "Grace", you: false)] }
        let model = NoteModel(route: .note(note.id), app: app)
        await model.load()
        try await shoot("26-history", app, HistoryView(note: model))
        app.route = .note(note.id)
        try await shoot("27-note-by-someone", app, RootView())
        app.route = nil

        fake.set { $0.report = FakeSync.report(refused: ["a change with a wrong signature"], keptNotes: [KeptNote(id: "01", title: "Plums (Ada)")], keysMissing: [MissingSpaceKey(epoch: 3, madeBy: "grace")]) }
        await app.sync.sync(garden.id)
        try await shoot("30-space-incomplete", app, NavigationStack { SpaceSyncScreen(space: garden) })
        fake.set { $0.report = FakeSync.report(role: "reader", keptHere: 3) }
        await app.sync.sync(garden.id)
        try await shoot("31-read-only", app, RootView())
        fake.set { $0.fails["people"] = .SyncOffline(message: ""); $0.fails["sync"] = .SyncOffline(message: ""); $0.fails["listen"] = .SyncOffline(message: "") }
        await app.sync.sync(garden.id)
        try await shoot("32-offline", app, NavigationStack { SpaceSyncScreen(space: garden) })
        try await shoot("33-people-offline", app, NavigationStack { PeopleScreen(space: garden) })
        fake.set { $0.fails = ["sync": .Sync(code: "signed_out", message: ""), "listen": .Sync(code: "signed_out", message: ""), "spaces": .Sync(code: "signed_out", message: ""), "devices": .Sync(code: "signed_out", message: "")] }
        await app.sync.sync(garden.id)
        try await shoot("34-signed-out", app, SpaceSheet { DevicesScreen() })
        try await shoot("35-server-signed-out", app, NavigationStack { CarrierScreen(carrier: server) })
        fake.set { $0.fails = [:] }
        await app.sync.tryAgain(garden.id)
        fake.set { $0.fails = ["sync": .Sync(code: "space_deleted", message: "")] }
        await app.sync.sync(garden.id)
        try await shoot("36-over", app, RootView())
        try await shoot("37-space-over", app, NavigationStack { SpaceSyncScreen(space: garden) })
        await store.signIn("Grace", MemoryCloud())
        await eventually { app.sync.iCloudAsks }
        try await shoot("38-other-icloud", app, NavigationStack { CarrierScreen(carrier: app.sync.iCloud!) })
    }

    /// Connecting with the code of the Mac: `-only-testing:KnodeTests/ShotTests/connecting`.
    @Test func connecting() async throws {
        let test = try TestLibrary()
        test.library.settings.welcomed = true
        let (fake, connection) = (FakeSync(), FakeConnection())
        fake.set {
            $0.hasAccount = true
            $0.spaces = [("G", "Garden"), ("W", "Work")].map { CarriedSpace(id: $0.0, name: $0.1, role: "owner", waiting: false, refused: false) }
        }
        var services = SyncServices.fake(fake)
        services.readCode = { _ in DeviceCode(server: "https://ada-mac.tail1234.ts.net", host: "ada-mac.tail1234.ts.net", account: "k7m2p9qxw4rtb6zdhn") }
        services.connect = { _, _, _ in connection }
        services.continuedWork = { FakeContinuedWork() }
        let app = try await AppModel.start(library: test.library, services: services)
        ConnectFlow.pause = .milliseconds(20)
        let flow = ConnectFlow(app: app)
        func screen(_ name: String, size: DynamicTypeSize = .large) async throws {
            // A new one each time: a screen that goes away takes its question with it.
            try await shoot(name, app, styles: size == .large ? [.light, .dark] : [.light], size: size, NavigationStack { ConnectScreen(flow: flow, keeps: true) })
        }
        try await shoot("60-devices-off", app, SpaceSheet { DevicesScreen() })
        try await screen("61-scan")
        flow.read("code", asks: true)
        try await screen("62-which-computer")
        flow.goOn()
        await eventually { flow.step == .compare(number: "042917") }
        try await screen("63-compare")
        try await screen("63-compare-large-text", size: .accessibility2)
        connection.says(.success(ConnectedPerson(phrase: newRecoveryPhrase(), name: "Ada", server: "https://ada-mac.tail1234.ts.net", spaces: ["G", "W", "gone"])))
        await eventually { flow.step == .who(name: "Ada", code: "k7m2-p9qx-w4rt-b6zd") }
        try await screen("64-who")
        flow.itIsMe()
        await eventually { flow.isDone && flow.step == .joined }
        try await screen("65-joined")
        try await screen("65-joined-large-text", size: .accessibility2)
        // One of this device: those the fake makes have another id, and never sync.
        let mine = app.space.id
        fake.set {
            $0.spaces = [(mine, "Garden"), ("W", "Work")].map { CarriedSpace(id: $0.0, name: $0.1, role: "owner", waiting: false, refused: false) }
            $0.isSlow = true
            $0.progress = SyncProgress(received: 1_300_000, expected: 4_100_000)
        }
        connection.says(.success(ConnectedPerson(phrase: app.sync.phrase ?? "", name: "Ada", server: "https://ada-mac.tail1234.ts.net", spaces: [mine, "W"])))
        let slow = ConnectFlow(app: app)
        slow.read("code", asks: false)
        await eventually { app.sync.progress[mine] != nil && app.keepsGoing }
        for (name, size) in [("65-coming", DynamicTypeSize.large), ("65-coming-large-text", .accessibility2)] {
            try await shoot(name, app, styles: size == .large ? [.light, .dark] : [.light], size: size, NavigationStack { ConnectScreen(flow: slow, keeps: true) })
        }
        try await shoot("65-coming-list", app, NavigationStack { NoteListView() })
        fake.set { $0.isSlow = false }
        await eventually { slow.isDone }
        let now = Int64(Date.now.timeIntervalSince1970)
        fake.set { $0.devices = [
            SyncDevice(id: "p", name: "Ada's iPhone", createdAt: now, lastSeenAt: now, current: true),
            SyncDevice(id: "m", name: "Ada's MacBook", createdAt: now, lastSeenAt: now - 300, current: false),
            SyncDevice(id: "o", name: "Old iPad", createdAt: now, lastSeenAt: now - 86_400 * 40, current: false),
        ] }
        try await shoot("66-devices", app, SpaceSheet { DevicesScreen() })
        try await shoot("67-advanced", app, NavigationStack { AdvancedSyncScreen() })
        try await shoot("68-sharing", app, SpaceSheet { SharingScreen() })
        fake.set { $0.fails["spaces"] = .SyncOffline(message: "") }
        await app.sync.refresh(app.sync.servers[0].id)
        try await shoot("69-mac-asleep", app, SpaceSheet { DevicesScreen() })
        services.connect = { _, _, _ in throw KnodeError.SyncOffline(message: "") }
        let two = try TestLibrary()
        let other = ConnectFlow(app: try await AppModel.start(library: two.library, services: services))
        other.read("code", asks: false)
        await eventually { if case .failed = other.step { true } else { false } }
        try await shoot("70-mac-away", app, NavigationStack { ConnectScreen(flow: other, keeps: true) })
    }

    /// The first run and Recently Deleted: `-only-testing:KnodeTests/ShotTests/firstRun`.
    @Test func firstRun() async throws {
        let test = try TestLibrary()
        var services = SyncServices.fake(FakeSync())
        let bare = try await AppModel.start(library: test.library, services: services)
        try await shoot("40-welcome", bare, WelcomeView())
        try await shoot("41-welcome-choice", bare, WelcomeView(path: [.choice]))
        try await shoot("42-welcome-new", bare, WelcomeView(path: [.choice, .new]))
        try await shoot("43-welcome-server", bare, WelcomeView(path: [.choice, .mine]))
        try await shoot("44-welcome-invited", bare, WelcomeView(path: [.choice, .invited]))
        try await shoot("45-welcome-choice-large-text", bare, size: .accessibility2, WelcomeView(path: [.choice]))
        services.sharedPhrase = MemorySecrets()
        let other = try TestLibrary()
        let app = try await AppModel.start(library: other.library, services: services)
        try await shoot("46-welcome-icloud", app, WelcomeView(path: [.choice, .mine]))
        let node = try await app.store.create(title: "Plums", body: "Ripe in September.\n\nMake jam.")
        _ = try await app.store.delete(node.id)
        app.section = .deleted
        try await shoot("47-recently-deleted", app, NavigationStack { NoteListView() })
        var note = try #require(try await app.store.deleted().first)
        try await shoot("48-deleted-note", app, DeletedNoteView(note: note))
        note.until = note.deletedAt + 30 * 86_400_000
        try await shoot("49-erased-elsewhere", app, List { DeletedRow(note: note) }.listStyle(.plain))
    }

    /// Search by meaning: `-only-testing:KnodeTests/ShotTests/searchByMeaning`.
    @Test func searchByMeaning() async throws {
        let test = try TestLibrary()
        test.library.settings.welcomed = true
        let fetcher = FakeFetcher()
        let app = try await AppModel.start(library: test.library, fetcher: fetcher)
        app.meaning.settle = .zero
        app.meaning.isLowPower = { false }
        try await shoot("20-settings", app, SettingsView())
        func screen(_ name: String, size: DynamicTypeSize = .large) async throws { try await shoot(name, app, size: size, NavigationStack { MeaningView() }) }
        try await screen("21-meaning-off")
        try await screen("21-meaning-off-large-text", size: .accessibility2)
        app.meaning.turnOn()
        fetcher.tell?(.progress(piece: "model.safetensors.0", bytes: 16_000_000))
        try await screen("22-meaning-downloading")
        fetcher.tell?(.waiting(true))
        try await screen("23-meaning-waiting")
        fetcher.tell?(.failed("The server that keeps the search model answered with something else (503). Try again later."))
        try await screen("24-meaning-failed")
        app.meaning.stopDownload()
        try await screen("25-meaning-stopped")
        await app.meaning.delete()

        let fixture = try #require(Bundle(for: FakeFetcher.self).url(forResource: "tiny-test", withExtension: nil, subdirectory: "Fixtures"))
        try FileManager.default.copyItem(at: fixture, to: test.library.models.appending(path: "multilingual-e5-small"))
        try await DemoNotes.fill(app)
        app.meaning.turnOn()
        while app.meaning.indexes[app.space.id]?.waiting != 0 { try await Task.sleep(for: .milliseconds(50)) }
        try await screen("26-meaning-on")
        app.meaning.isLowPower = { true }
        for number in 1...3 { _ = try await app.store.create(title: "Trip \(number)", body: "Trains and a map") }
        app.changed()
        app.query = "trains"
        try await shoot("27-search-still-indexing", app, NavigationStack { NoteListView() })
    }
}
