import Foundation
import SQLite3
import KnodeCloudMirrorTesting
import KnodeCore
import SwiftUI
import Testing
@testable import Knode

@MainActor
func eventually(_ what: Comment? = nil, within seconds: Double = 10, _ isTrue: @MainActor () async throws -> Bool) async rethrows {
    let end = Date(timeIntervalSinceNow: seconds)
    while Date() < end {
        if try await isTrue() { return }
        try? await Task.sleep(for: .milliseconds(30))
    }
    Issue.record(what ?? "It did not happen in time")
}

/// Every state and every error of sync, with a server that says what the test wants.
@MainActor
@Suite(.serialized)
struct SyncTests {
    private func start(_ test: borrowing TestLibrary, _ services: SyncServices) async throws -> AppModel {
        test.library.settings.welcomed = true
        let app = try await AppModel.start(library: test.library, services: services)
        await app.sync.becomeActive()
        return app
    }

    /// An app whose open space goes through a server.
    private func shared(_ test: borrowing TestLibrary, _ fake: FakeSync, secrets: MemorySecrets = MemorySecrets()) async throws -> AppModel {
        let app = try await start(test, .fake(fake, secrets: secrets))
        try await app.sync.setUpServer("notes.example.com", name: "Ada")
        try await app.sync.turnOn(app.space.id, through: app.sync.servers[0])
        return app
    }

    @Test func nothingIsOnAtFirst() async throws {
        let test = try TestLibrary()
        let app = try await start(test, SyncServices(secrets: MemorySecrets()))
        #expect(!app.sync.isOn && !app.sync.hasICloud && app.sync.offers.isEmpty)
        #expect(app.sync.status(of: app.space.id) == .localOnly)
        #expect(app.canWrite)
        await #expect(throws: SyncProblem("no_icloud")) { try await app.sync.setUpICloud() }
    }

    /// The switch for iCloud is only in the builds that have it.
    @Test(arguments: [false, true]) func theICloudSwitch(hasICloud: Bool) async throws {
        let test = try TestLibrary()
        let app = try await start(test, hasICloud ? .iCloud(MemoryCloud(), shared: MemorySecrets()) : SyncServices(secrets: MemorySecrets()))
        #expect(app.sync.hasICloud == hasICloud)
        let window = UIWindow(windowScene: try #require(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first))
        window.rootViewController = UIHostingController(rootView: NavigationStack { SpaceSyncScreen(space: app.space) }.environment(app))
        window.isHidden = false
        defer { window.isHidden = true }
        func has(_ type: UIView.Type, in view: UIView) -> Bool { view.isKind(of: type) || view.subviews.contains { has(type, in: $0) } }
        for _ in 0..<50 where !has(UICollectionViewCell.self, in: window) { try await Task.sleep(for: .milliseconds(100)) }
        try await Task.sleep(for: .milliseconds(200))
        #expect(has(UICollectionViewCell.self, in: window))
        #expect(has(UISwitch.self, in: window) == hasICloud)
    }

    @Test func aNewServerMakesAPhraseAndShowsItUntilItIsKept() async throws {
        let test = try TestLibrary()
        let (fake, secrets) = (FakeSync(), MemorySecrets())
        let app = try await start(test, .fake(fake, secrets: secrets))
        #expect(try await app.sync.setUpServer(" notes.example.com/ ", name: "Ada", code: " c0de "))
        #expect(fake.calls.contains("register Ada c0de"))
        #expect(app.sync.servers.map(\.address) == ["https://notes.example.com"])
        #expect(app.sync.phrase?.split(separator: " ").count == 24)
        #expect(app.sync.myCode == "abcd-efgh-ijkl-mnop")
        #expect(app.sync.phraseUnseen)
        // Closed before the person kept the words: it goes on saying so.
        let later = SyncCenter(library: test.library, services: .fake(fake, secrets: secrets))
        #expect(later.phraseUnseen && later.servers.count == 1)
        later.phraseKept()
        #expect(!SyncCenter(library: test.library, services: .fake(fake, secrets: secrets)).phraseUnseen)
        await #expect(throws: SyncProblem("carrier_exists")) { try await app.sync.setUpServer("https://notes.example.com", name: "Ada") }
    }

    @Test func aFailedSetUpLeavesNothingUnlessTheAccountMayBeOpen() async throws {
        let test = try TestLibrary()
        let (fake, secrets) = (FakeSync(), MemorySecrets())
        let app = try await start(test, .fake(fake, secrets: secrets))
        fake.set { $0.fails["register"] = .Sync(code: "invite_required", message: "a code") }
        await #expect(throws: SyncProblem("invite_required", "a code")) { try await app.sync.setUpServer("a.example.com", name: "Ada") }
        #expect(secrets.names.isEmpty && !app.sync.isOn)
        fake.set { $0.fails["register"] = .SyncOffline(message: "cut") }
        await #expect(throws: SyncProblem("offline", "cut")) { try await app.sync.setUpServer("a.example.com", name: "Ada") }
        let kept = app.sync.phrase
        #expect(kept != nil)
        fake.set { $0.fails = [:]; $0.hasAccount = true }
        #expect(try await app.sync.setUpServer("a.example.com", name: "Ada"))
        #expect(app.sync.phrase == kept)
        await #expect(throws: SyncProblem.self) { try await app.sync.setUpServer("not an address", name: "Ada") }
    }

    @Test func aPhraseTypedOnAnotherDeviceJoinsAndNeverOpensAnAccount() async throws {
        let test = try TestLibrary()
        let (fake, secrets) = (FakeSync(), MemorySecrets())
        let app = try await start(test, .fake(fake, secrets: secrets))
        let words = newRecoveryPhrase()
        await #expect(throws: SyncProblem("unknown_account", "no account")) {
            try await app.sync.setUpServer("a.example.com", name: "", typed: words)
        }
        #expect(!fake.calls.contains { $0.hasPrefix("register") } && secrets.names.isEmpty)
        fake.set { $0.hasAccount = true; $0.spaces = [CarriedSpace(id: "01K0000000000000000000000A", name: "Garden", role: "owner", waiting: false, refused: false)] }
        #expect(try await !app.sync.setUpServer("a.example.com", name: "", typed: "  " + words.uppercased().replacing(" ", with: "\n") + " "))
        #expect(app.sync.phrase == words)
        #expect(app.sync.offers.map(\.space.name) == ["Garden"])
        await #expect(throws: SyncProblem("other_phrase")) { try await app.sync.setUpServer("b.example.com", name: "", typed: newRecoveryPhrase()) }
    }

    @Test func aReaderKeepsASpaceToWriteInAlsoBeforeTheFirstRound() async throws {
        let test = try TestLibrary()
        let (fake, secrets) = (FakeSync(), MemorySecrets())
        let garden = try await test.library.create(named: "Garden")
        let app = try await start(test, .fake(fake, secrets: secrets))
        let own = try await test.library.create(named: AppModel.firstSpaceName)
        app.reloadSpaces()
        await app.open(own)
        fake.set {
            $0.hasAccount = true
            $0.spaces = [CarriedSpace(id: garden.id, name: "Garden", role: "reader", waiting: false, refused: false)]
            $0.fails["sync"] = .SyncOffline(message: "")
        }
        _ = try await app.sync.setUpServer("a.example.com", name: "", typed: newRecoveryPhrase())
        _ = try await app.sync.bring(#require(app.sync.offers.first))
        #expect(!app.sync.canWrite(in: garden.id))
        #expect(app.library.settings.readOnlySpaces == [garden.id])
        app.library.settings.welcomed = false
        await app.welcome(person: "Ada")
        #expect(app.space.id == garden.id)
        #expect(app.spaces.contains { $0.id == own.id })
    }

    @Test func everyReportHasItsState() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        let id = app.space.id
        func status(_ report: SyncReport) async -> SyncStatus {
            fake.set { $0.report = report }
            await app.sync.sync(id)
            return app.sync.status(of: id)
        }
        if case .upToDate = await status(FakeSync.report()) {} else { Issue.record("not up to date") }
        #expect(await status(FakeSync.report(waiting: 1)) == .incomplete)
        #expect(await status(FakeSync.report(missing: 2)) == .incomplete)
        #expect(await status(FakeSync.report(refused: ["a wrong signature"])) == .incomplete)
        #expect(await status(FakeSync.report(keysMissing: [MissingSpaceKey(epoch: 3, madeBy: "ada")])) == .incomplete)
        // Files come when a note is opened: the space is up to date without them.
        if case .upToDate = await status(FakeSync.report(missingFiles: 4)) {} else { Issue.record("files hold it back") }
    }

    @Test func everyErrorHasItsState() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        let id = app.space.id
        func status(_ error: KnodeError) async -> SyncStatus {
            fake.set { $0.fails["sync"] = error }
            await app.sync.sync(id)
            return app.sync.status(of: id)
        }
        #expect(await status(.SyncOffline(message: "away")) == .offline(waiting: true))
        for code in ["log", "key", "disk_full", "limit_reached", "something_new"] {
            #expect(await status(.Sync(code: code, message: "why")) == .needsAttention(SyncProblem(code, "why")))
        }
        fake.set { $0.fails = [:] }
        await app.sync.tryAgain(id)
        if case .upToDate = app.sync.status(of: id) {} else { Issue.record("it did not recover") }
        for code in ["signed_out", "unknown_account", "wrong_host"] {
            #expect(await status(.Sync(code: code, message: "why")) == .needsAttention(SyncProblem(code, "why")))
            #expect(app.sync.problems[app.sync.servers[0].id]?.code == code)
            fake.set { $0.fails = [:] }
            await app.sync.tryAgain(id)
        }
        // A key is about one space.
        #expect(await status(.Sync(code: "key", message: "")).needsPerson && app.sync.problems.isEmpty)
    }

    @Test func everyCodeHasWordsOfItsOwn() {
        let codes = ["offline", "signed_out", "unknown_account", "invite_required", "no_invitation", "space_deleted", "gone", "other_phrase", "carrier_exists",
                     "other_carrier", "owns_shared", "wrong_name", "not_let_in", "log", "key", "wrong_host", "bad_address", "disk_full", "limit_reached",
                     "last_owner", "owners_only", "not_allowed", "no_teams", "bad_link", "wrong_space", "already_member", "not_member", "not_waiting", "already_owner", "too_large", "contents_changed", "nothing_to_share"]
        for code in codes {
            let said = SyncProblem(code, "RAW").localizedDescription
            #expect(code == "owns_shared" || !said.contains("RAW"), "\(code)")
            for word in ["carrier", "epoch", "end-to-end", " engine"] { #expect(!said.lowercased().contains(word), "\(code)") }
        }
        #expect(SyncProblem("owns_shared", "you own Garden").localizedDescription.contains("Garden"))
        #expect(SyncProblem("new_one", "the server is tired").localizedDescription == "The server is tired.")
    }

    @Test(arguments: ["gone", "space_deleted"]) func aSpaceThatIsOverStaysHereAndCanBeChanged(_ code: String) async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        let id = app.space.id
        fake.set { $0.report = FakeSync.report(role: "reader") }
        await app.sync.sync(id)
        #expect(!app.canWrite)
        fake.set { $0.fails["sync"] = .Sync(code: code, message: "") }
        await app.sync.sync(id)
        #expect(app.sync.status(of: id) == .over(deleted: code == "space_deleted"))
        #expect(app.canWrite && fake.calls.contains("remove"))
        let rounds = fake.calls.count { $0 == "sync" }
        await app.sync.syncAll()
        #expect(fake.calls.count { $0 == "sync" } == rounds)
        app.sync.forget(id)
        #expect(app.sync.status(of: id) == .localOnly && app.spaces.contains { $0.id == id })
    }

    @Test func aReaderIsToldOnceAndNothingTheyWroteIsLost() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        let id = app.space.id
        fake.set { $0.report = FakeSync.report(role: "reader", keptHere: 3) }
        await app.sync.sync(id)
        #expect(!app.canWrite && app.sync.saysReadOnly(id))
        app.sync.readOnlySaid(id)
        #expect(!app.sync.saysReadOnly(id))
        app.newNote()
        #expect(app.route == nil && app.error == nil && app.toast != nil)
        // The share sheet leaves it out.
        #expect(test.library.writableSpaces().isEmpty)
        // The space changed under a note being written.
        let note = UnsavedNote(id: UUID(), space: id, node: nil, title: "Plums", body: "In July", baseTitle: "", baseBody: "", section: .recent)
        app.unsaved.keep(note)
        app.couldNotSave(note, StoreError.readOnly)
        #expect(app.stranded == [note] && app.error != nil)
        app.copyStranded()
        #expect(app.stranded.isEmpty && app.unsaved.notes.isEmpty)
        fake.set { $0.report = FakeSync.report(role: "editor") }
        await app.sync.sync(id)
        #expect(app.canWrite && test.library.writableSpaces().count == 1)
    }

    @Test func changesHereAreSentSoonAndTogether() async throws {
        SyncCenter.pause = .milliseconds(300)
        defer { SyncCenter.pause = .seconds(2) }
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        // Listening says once that there may be news.
        try await Task.sleep(for: .milliseconds(300))
        let before = fake.calls.count { $0 == "sync" }
        for _ in 0..<5 { app.changed() }
        #expect(fake.calls.count { $0 == "sync" } == before)
        await eventually { fake.calls.count { $0 == "sync" } > before }
        try await Task.sleep(for: .milliseconds(500))
        #expect(fake.calls.count { $0 == "sync" } == before + 1)
    }

    @Test func newsOfTheServerBringsChangesToTheLists() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        let seen = app.revision
        fake.set { $0.report = FakeSync.report(changed: true); $0.news = 1 }
        await eventually { app.revision > seen }
    }

    @Test func aServerThatComesBackIsUsedAgain() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        fake.set { $0.fails["listen"] = .SyncOffline(message: "away"); $0.fails["sync"] = .SyncOffline(message: "away") }
        await eventually { if case .offline = app.sync.status(of: app.space.id) { true } else { false } }
        fake.set { $0.fails = [:] }
        await eventually { if case .upToDate = app.sync.status(of: app.space.id) { true } else { false } }
    }

    @Test func leavingTheScreenEndsARoundThatDoesNotAnswer() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        fake.set { $0.isSlow = true }
        Task { await app.sync.sync(app.space.id) }
        await eventually { app.sync.status(of: app.space.id) == .syncing }
        app.enterBackground()
        await eventually { openFiles(under: test.library.folder.deletingLastPathComponent()).isEmpty }
        #expect(app.sync.status(of: app.space.id) == .offline(waiting: true))
        fake.set { $0.isSlow = false }
        await app.becomeActive()
        await eventually { if case .upToDate = app.sync.status(of: app.space.id) { true } else { false } }
        // A moment that iOS gives in the background syncs, and lets go of everything again.
        app.enterBackground()
        try await Task.sleep(for: .seconds(1))
        let rounds = fake.calls.count { $0 == "sync" }
        await app.syncInBackground()
        #expect(fake.calls.count { $0 == "sync" } > rounds)
        #expect(openFiles(under: test.library.folder.deletingLastPathComponent()).isEmpty)
    }

    @Test func pullingAListWaitsForTheRoundButNotForever() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        let rounds = fake.calls.count { $0 == "sync" }
        await app.refresh()
        #expect(fake.calls.count { $0 == "sync" } > rounds)
        #expect(app.sync.status(of: app.space.id) != .syncing)

        // It ends with the round and not before, and with one that never does, at the limit.
        fake.set { $0.isSlow = true }
        Task { try? await Task.sleep(for: .seconds(1)); fake.set { $0.isSlow = false } }
        var began = Date()
        await app.refresh()
        #expect((0.9..<8).contains(Date().timeIntervalSince(began)))
        fake.set { $0.isSlow = true }
        began = Date()
        await app.refresh(limit: .seconds(1))
        #expect((0.9..<5).contains(Date().timeIntervalSince(began)))
        fake.set { $0.isSlow = false }
    }

    @Test func aSlowServerNeverHoldsTheNotes() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        fake.set { $0.isSlow = true }
        Task { await app.sync.sync(app.space.id) }
        await eventually { app.sync.status(of: app.space.id) == .syncing }
        let began = Date()
        _ = try await app.store.create(title: "Plums", body: "")
        #expect(try await app.store.recent().count == 1 && Date().timeIntervalSince(began) < 1)
        fake.set { $0.isSlow = false }
    }

    @Test func anInvitationOfANewServerOpensAnAccountAndWaits() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await start(test, {
            var services = SyncServices.fake(fake)
            services.readLink = { link in
                guard link.contains("#") else { throw KnodeError.Sync(code: "bad_link", message: "") }
                return TeamInviteLink(server: "https://notes.example.com", code: "abc")
            }
            return services
        }())
        let link = "https://notes.example.com/i/abc#root.secret"
        await #expect(throws: SyncProblem("bad_link")) { try await app.sync.look(at: "https://notes.example.com/i/abc") }
        #expect(try await app.sync.look(at: link) == .newServer(name: "notes.example.com", address: "https://notes.example.com"))
        // Looking asks nobody and opens nothing.
        #expect(fake.calls.isEmpty && !app.sync.isOn)
        #expect(try await app.sync.accept(" \(link)\n", name: "Grace"))
        #expect(fake.calls.contains("register Grace abc"))
        #expect(app.sync.offers.map(\.space.waiting) == [true])
        #expect(try await app.sync.look(at: link) == .known(FakeSync.invited))
        fake.set { $0.spaces = [CarriedSpace(id: "S", name: "", role: "", waiting: false, refused: true)]; $0.news = 1 }
        await eventually { app.sync.offers.first?.space.refused == true }
        // Neither the link nor what follows its # is anywhere on this device.
        for file in FileManager.default.enumerator(at: test.library.sync, includingPropertiesForKeys: nil)?.compactMap({ $0 as? URL }) ?? [] {
            #expect((try? String(contentsOf: file, encoding: .utf8))?.contains("secret") != true)
        }
    }

    @Test func aPhraseMadeForAnInvitationThatFailsIsStillShown() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        var services = SyncServices.fake(fake)
        services.readLink = { _ in TeamInviteLink(server: "https://notes.example.com", code: "abc") }
        let app = try await start(test, services)
        fake.set { $0.fails["accept"] = .Sync(code: "no_invitation", message: "") }
        #expect(try await app.sync.accept("https://notes.example.com/i/abc#a.b", name: "Grace"))
        #expect(app.sync.acceptProblem == SyncProblem("no_invitation"))
        await #expect(throws: SyncProblem("no_invitation")) { try await app.sync.accept("https://notes.example.com/i/abc#a.b", name: "Grace") }
    }

    @Test func peopleAreAskedOfTheServerAndErrorsAreKept() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        let id = app.space.id
        #expect(try await app.sync.invite(to: id, as: .editor, days: 7).link.contains("#"))
        try await app.sync.letIn("grace", to: id, as: .reader)
        try await app.sync.setRole(.admin, of: "grace", in: id)
        try await app.sync.passOwnership(of: id, to: "grace")
        try await app.sync.refuse("alan", in: id)
        try await app.sync.removePerson("grace", from: id)
        try await app.sync.changeKey(of: id)
        for call in ["invite editor", "letIn grace reader", "setRole grace admin", "passOwnership grace", "refuse alan", "removePerson grace", "changeKey"] {
            #expect(fake.calls.contains(call), "\(call)")
        }
        fake.set { $0.fails["leave"] = .Sync(code: "last_owner", message: ""); $0.fails["deleteSpace"] = .Sync(code: "wrong_name", message: "") }
        await #expect(throws: SyncProblem("last_owner")) { try await app.sync.leaveSpace(id) }
        await #expect(throws: SyncProblem("wrong_name")) { try await app.sync.deleteFromServer(id, typed: "Gardn") }
        #expect(app.sync.isShared(id))
        fake.set { $0.fails = [:] }
        try await app.sync.deleteFromServer(id, typed: "Garden")
        #expect(app.sync.status(of: id) == .localOnly && app.spaces.contains { $0.id == id })
    }

    @Test func rolesGiveAndManageWhatTheTableSays() {
        #expect(Role.owner.gives == [.reader, .editor, .admin] && Role.admin.gives == [.reader, .editor] && Role.editor.gives.isEmpty)
        #expect(Role.owner.manages(.admin) && !Role.owner.manages(.owner) && Role.admin.manages(.reader) && !Role.admin.manages(.admin) && !Role.reader.manages(.reader))
    }

    @Test func theHistorySaysWhoWroteWhat() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        let made = try await app.store.create(title: "Plums", body: "")
        let change = try #require(try await app.store.lastChange(of: made.id))
        fake.set { $0.authors = [ChangeAuthor(change: change, account: "grace", name: "Grace", you: false)] }
        let note = NoteModel(route: .note(made.id), app: app)
        await note.load()
        #expect(note.author?.name == "Grace")
        #expect(try await note.history().authors[change]?.name == "Grace")
    }

    @Test func aLinkToANoteKeepsItsTitleHere() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        let made = try await app.store.create(title: "Plums", body: "")
        _ = try await app.sync.share(made.id, title: "Plums", of: app.space.id, days: nil)
        fake.set { $0.links = [NoteLink(id: "l1", createdAt: 1, expiresAt: nil), NoteLink(id: "l2", createdAt: 1, expiresAt: 9)] }
        #expect(try await app.sync.sharedNotes(on: app.sync.servers[0]).map(\.title) == ["Plums", nil])
        try await app.sync.stopSharing("l1", on: app.sync.servers[0])
        #expect(fake.calls.contains("stopSharing l1"))
    }

    @Test func erasingANoteEndsTheLinksThatShowItOnceTheServerAnswers() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        let plums = "01JZN0TE000000000000000000"
        // A change needs someone who made it.
        _ = try await app.store.create(title: "Another", body: "")
        _ = try await app.sync.share(plums, title: "Plums", of: app.space.id, days: nil)
        fake.set { $0.links = [NoteLink(id: "l1", createdAt: 1, expiresAt: nil)] }
        let server = app.sync.servers[0]
        #expect(app.sync.links(showing: plums).map(\.title) == ["Plums"])
        #expect(app.sync.links(showing: "another").isEmpty)
        // Not here, and nobody erased it: it may come back.
        let gone = try await app.sync.sharedNotes(on: server)
        #expect(gone.map(\.isGone) == [true] && gone[0].over == nil)

        try erase(plums, in: app.space.url)
        fake.set { $0.fails["stopSharing"] = .SyncOffline(message: "") }
        #expect(try await app.sync.sharedNotes(on: server).map(\.over) == [.ending])
        fake.set { $0.fails = [:]; $0.links = [] }
        await app.sync.sync(app.space.id)
        #expect(fake.calls.contains("stopSharing l1"))
        let told = try await app.sync.sharedNotes(on: server)
        #expect(told.map(\.title) == ["Plums"] && told[0].hasEnded)
        // Before it leaves the list the server is asked again.
        try await app.sync.stopSharing("l1", on: server)
        #expect(try await app.sync.sharedNotes(on: server).isEmpty && fake.calls.filter { $0 == "stopSharing l1" }.count == 3)
    }

    @Test func oneLinkThatEndedAlreadyDoesNotKeepTheOthers() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        let made = try await app.store.create(title: "Plums", body: "")
        _ = try await app.sync.share(made.id, title: "Plums", of: app.space.id, days: nil)
        let contents = try await app.sync.previewLink(to: app.space.id, everything: false)
        _ = try await app.sync.share(app.space.id, everything: false, contents: contents, days: nil)
        let links = app.sync.links(showing: made.id)
        #expect(links.map(\.id) == ["l1", "l2"])
        fake.set { $0.missing = ["l1"] }
        try await app.sync.stopSharing(links)
        #expect(fake.calls.contains("stopSharing l2") && app.sync.links(showing: made.id).isEmpty)
    }

    @Test func linksOfAServerThatIsAwayAreListedAndThoseOfOneThatWentAreSaid() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        let made = try await app.store.create(title: "Plums", body: "")
        _ = try await app.sync.share(made.id, title: "Plums", of: app.space.id, days: nil)
        let server = app.sync.servers[0]
        fake.set { $0.fails["links"] = .SyncOffline(message: ""); $0.fails["stopSharing"] = .SyncOffline(message: "") }
        await #expect(throws: SyncProblem.self) { try await app.sync.sharedNotes(on: server) }
        #expect(app.sync.knownLinks(on: server).map(\.title) == ["Plums"] && app.sync.linksWorking(on: server) == 1)
        // What cannot be ended keeps the server.
        await #expect(throws: SyncProblem.self) { try await app.sync.remove(server, endingLinks: true) }
        #expect(app.sync.servers == [server])
        #expect(try await app.sync.remove(server) == 1)
        let left = app.sync.links(showing: made.id)
        #expect(left.count == 1)
        await #expect(throws: SyncProblem("link_server_gone")) { try await app.sync.stopSharing(left) }
    }

    @Test func aLinkTakenForEndedThatWorksIsEnded() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        let plums = "01JZN0TE000000000000000000"
        _ = try await app.store.create(title: "Another", body: "")
        _ = try await app.sync.share(plums, title: "Plums", of: app.space.id, days: nil)
        let server = app.sync.servers[0]
        try erase(plums, in: app.space.url)
        // As an app of before took any answer without a link for the end of it.
        fake.set { $0.missing = ["l1"]; $0.links = [NoteLink(id: "l1", createdAt: 1, expiresAt: nil)] }
        await app.sync.sync(app.space.id)
        #expect(app.sync.knownLinks(on: server).map(\.hasEnded) == [true])
        fake.set { $0.missing = [] }
        let told = try await app.sync.sharedNotes(on: server)
        #expect(told.map(\.hasEnded) == [true] && fake.state.withLock { $0.links.isEmpty })
    }

    /// As the core leaves a note when a person erases it, which the app cannot do.
    private func erase(_ note: String, in space: URL) throws {
        var file: OpaquePointer?
        #expect(sqlite3_open(space.appending(path: "knode.db").path, &file) == SQLITE_OK)
        let purge = "INSERT INTO changes (changed_at, changed_by, action, subject) SELECT 1, MIN(id), 'node.purge', '\(note)' FROM provenance"
        #expect(sqlite3_exec(file, purge, nil, nil, nil) == SQLITE_OK)
        sqlite3_close(file)
    }

    @Test func erasingANoteEndsItsLinksAlsoWhereSyncIsOff() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        let made = try await app.store.create(title: "Plums", body: "")
        _ = try await app.sync.share(made.id, title: "Plums", of: app.space.id, days: nil)
        try await app.sync.turnOff(app.space.id)
        try await app.store.delete(made.id)
        let gone = try #require(try await app.store.deleted().first)
        await app.erase(gone)
        await eventually { fake.calls.contains { $0.hasPrefix("stopSharing") } }
    }

    /// The package is in the backup of an iPhone, and what the app knows of sync is not.
    @Test func aSpaceFromABackupLetsGoOfASyncNobodyKnowsOf() async throws {
        let test = try TestLibrary()
        let app = try await AppModel.start(library: test.library, services: .fake(FakeSync()))
        var file: OpaquePointer?
        #expect(sqlite3_open(app.space.url.appending(path: "knode.db").path, &file) == SQLITE_OK)
        defer { sqlite3_close(file) }
        #expect(sqlite3_exec(file, "INSERT INTO sync_state VALUES ('device', '01JZDEV1CE0000000000000000'), ('read_only', '1')", nil, nil, nil) == SQLITE_OK)
        func known() -> Int32 {
            var statement: OpaquePointer?
            defer { sqlite3_finalize(statement) }
            guard sqlite3_prepare_v2(file, "SELECT count(*) FROM sync_state WHERE key IN ('device', 'read_only')", -1, &statement, nil) == SQLITE_OK, sqlite3_step(statement) == SQLITE_ROW else { return -1 }
            return sqlite3_column_int(statement, 0)
        }
        #expect(known() == 2)
        await app.sync.becomeActive()
        #expect(known() == 0)
        _ = try await app.store.create(title: "Plums", body: "")
    }

    @Test func aSpaceIsElsewhereOnlyWhenAllOfItWasSent() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        let id = app.space.id
        #expect(await app.sync.isElsewhere(id))
        fake.set { $0.hasChanges = true }
        #expect(await !app.sync.isElsewhere(id))
        fake.set { $0.hasChanges = false; $0.fails["sync"] = .Sync(code: "space_deleted", message: "") }
        await app.sync.sync(id)
        #expect(await !app.sync.isElsewhere(id))
        try await app.sync.turnOff(id)
        #expect(await !app.sync.isElsewhere(id))
    }

    @Test func aLinkFollowsItsNoteToAnotherSpace() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        // The note is in another space, as one that moved there.
        let other = try await test.library.create(named: "Work")
        let there = test.library.store(for: other)
        let moved = try await there.create(title: "Plums", body: "")
        await there.release()
        _ = try await app.sync.share(moved.id, title: "Plums", of: app.space.id, days: nil)
        fake.set { $0.links = [NoteLink(id: "l1", createdAt: 1, expiresAt: nil)] }
        #expect(try await app.sync.sharedNotes(on: app.sync.servers[0]).map(\.isGone) == [false])
    }

    @Test func aBookOfBeforeLinksWereFollowedIsRead() throws {
        let old = Data(#"{"carriers":[],"spaces":{},"phraseUnseen":false,"links":{"l1":"Plums"}}"#.utf8)
        #expect(try JSONDecoder().decode(SyncBook.self, from: old).links == ["l1": "Plums"])
    }

    @Test func aLinkToASpaceSaysWhatItShowsBefore() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        let shows = try await app.sync.previewLink(to: app.space.id, everything: false)
        #expect((shows.notes, shows.leftOut) == (3, 2))
        #expect(fake.calls.contains("preview all false"))
        let made = try await app.sync.share(app.space.id, everything: false, contents: shows, days: 1)
        #expect(fake.calls.contains("shareSpace all false d3 86400"))
        fake.set {
            $0.links = [NoteLink(id: made.id, createdAt: 1, expiresAt: nil)]
            $0.storage = CloudStorage(space: 9, yours: 9, countsForYou: true, used: 95, limit: 100, almostFull: true)
        }
        #expect(try await app.sync.sharedNotes(on: app.sync.servers[0]).map(\.title) == ["All the notes of Garden"])
        #expect(await app.sync.cloudStorage(of: app.space.id)?.almostFull == true)
    }

    @Test func stoppingTheLastWayKeepsThePhraseAndTheSpaces() async throws {
        let test = try TestLibrary()
        let (fake, secrets) = (FakeSync(), MemorySecrets())
        let app = try await shared(test, fake, secrets: secrets)
        fake.set { $0.devices = [SyncDevice(id: "d1", name: "Phone", createdAt: 1, lastSeenAt: 1, current: true)]; $0.fails["deleteAccount"] = .Sync(code: "owns_shared", message: "you own Garden") }
        await #expect(throws: SyncProblem("owns_shared", "you own Garden")) { try await app.sync.deleteAccount(on: app.sync.servers[0]) }
        #expect(app.sync.isOn && app.sync.isShared(app.space.id))
        try await app.sync.remove(app.sync.servers[0])
        #expect(fake.calls.contains("signOut d1") && !app.sync.isOn && Array(secrets.names) == ["phrase"] && app.sync.keepsPhrase)
        #expect(app.spaces.contains { $0.id == app.space.id } && app.sync.status(of: app.space.id) == .localOnly)

        // A try that fails does not take a phrase that was here before it.
        let kept = app.sync.phrase
        fake.set { $0.hasAccount = false; $0.fails["register"] = .Sync(code: "invite_required", message: "") }
        await #expect(throws: SyncProblem("invite_required")) { try await app.sync.setUpServer("notes.example.com", name: "Ada") }
        #expect(app.sync.phrase == kept && kept != nil)
        app.sync.forgetKeptPhrase()
        #expect(secrets.names.isEmpty && !app.sync.keepsPhrase)
    }

    @Test func deletingRefusesWhatWouldBeLostUntilThePersonGoesOn() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        let refusal = KnodeError.Sync(code: "files_missing", message: "2 files")
        fake.set { $0.fails["deleteAccount"] = refusal; $0.fails["deleteSpace"] = refusal }
        let server = app.sync.servers[0]
        await #expect(throws: SyncProblem("files_missing", "2 files")) { try await app.sync.deleteFromServer(app.space.id, typed: "Garden") }
        await #expect(throws: SyncProblem("files_missing", "2 files")) { try await app.sync.deleteAccount(on: server) }
        #expect(app.sync.isShared(app.space.id) && SyncProblem("files_missing").losesSomething)
        try await app.sync.deleteAccount(on: server, anyway: true)
        #expect(fake.calls.contains("deleteAccount 1") && fake.calls.contains("deleteAccountAnyway 1") && !app.sync.isOn)
    }

    @Test func aRestoredPhoneWithoutItsKeychainAsksForThePhrase() async throws {
        let test = try TestLibrary()
        let fake = FakeSync()
        let app = try await shared(test, fake)
        let other = SyncCenter(library: test.library, services: .fake(fake, secrets: MemorySecrets()))
        await other.becomeActive()
        #expect(other.status(of: app.space.id) == .needsAttention(SyncProblem("signed_out")))
        #expect(try test.library.sync.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup == true)
    }

    @Test func theKeychainOfTheDeviceKeepsAndForgets() throws {
        let keychain = DeviceKeychain(service: "md.knode.tests.\(UUID().uuidString)")
        #expect(try keychain.read("phrase") == nil)
        try keychain.write("one", as: "phrase")
        try keychain.write("two", as: "phrase")
        #expect(try keychain.read("phrase") == "two")
        try keychain.remove("phrase")
        #expect(try keychain.read("phrase") == nil)
    }
}

/// Two devices of one person with the real core, over an iCloud in memory.
@MainActor
@Suite(.serialized)
struct ICloudSyncTests {
    private func device(_ test: borrowing TestLibrary, _ cloud: MemoryCloud, store: MemoryStore? = nil, shared: MemorySecrets) async throws -> AppModel {
        test.library.settings.welcomed = true
        let app = try await AppModel.start(library: test.library, services: .iCloud(cloud, store: store, shared: shared))
        await app.becomeActive()
        return app
    }

    @Test func theWelcomeOpensTheSpaceBroughtFromAnotherDevice() async throws {
        let one = try TestLibrary(), two = try TestLibrary()
        let (cloud, shared) = (MemoryCloud(), MemorySecrets())
        let phone = try await device(one, cloud, shared: shared)
        try await phone.sync.setUpICloud()
        try await phone.sync.turnOn(phone.space.id, through: #require(phone.sync.iCloud))
        await phone.sync.syncAll()

        let pad = try await device(two, cloud, shared: shared)
        try await pad.sync.setUpICloud()
        await pad.sync.becomeActive()
        _ = try await pad.sync.bring(#require(pad.sync.offers.first))
        pad.library.settings.welcomed = false
        await pad.welcome(person: "Ada")
        #expect(pad.space.id == phone.space.id)
        #expect(pad.sheet == nil)
        // The empty space of the new install goes: nobody wrote in it.
        #expect(pad.spaces.map(\.id) == [phone.space.id])
        #expect(pad.error == nil)
    }

    @Test func aNewSpaceAskedForAfterBringingOneIsAnother() async throws {
        let one = try TestLibrary(), two = try TestLibrary()
        let (cloud, shared) = (MemoryCloud(), MemorySecrets())
        let phone = try await device(one, cloud, shared: shared)
        try await phone.sync.setUpICloud()
        try await phone.sync.turnOn(phone.space.id, through: #require(phone.sync.iCloud))
        await phone.sync.syncAll()

        let pad = try await device(two, cloud, shared: shared)
        try await pad.sync.setUpICloud()
        await pad.sync.becomeActive()
        _ = try await pad.sync.bring(#require(pad.sync.offers.first))
        pad.library.settings.welcomed = false
        await pad.welcome(person: "Ada", space: "Ideas")
        #expect(pad.space.name == "Ideas")
        #expect(pad.sync.carrier(of: pad.space.id) == nil)
        #expect(pad.spaces.count == 2)
        #expect(pad.spaces.first { $0.id == phone.space.id }?.name == phone.space.name)
    }

    @Test func theWelcomeKeepsAFirstSpaceSomeoneWroteIn() async throws {
        let one = try TestLibrary(), two = try TestLibrary()
        let (cloud, shared) = (MemoryCloud(), MemorySecrets())
        let phone = try await device(one, cloud, shared: shared)
        try await phone.sync.setUpICloud()
        try await phone.sync.turnOn(phone.space.id, through: #require(phone.sync.iCloud))
        await phone.sync.syncAll()

        let pad = try await device(two, cloud, shared: shared)
        let node = try await pad.store.create(title: "Shared before the welcome", body: "")
        _ = try await pad.store.delete(node.id)
        try await pad.sync.setUpICloud()
        await pad.sync.becomeActive()
        _ = try await pad.sync.bring(#require(pad.sync.offers.first))
        pad.library.settings.welcomed = false
        await pad.welcome(person: "Ada")
        #expect(pad.space.id == phone.space.id)
        #expect(pad.spaces.count == 2)
    }

    @Test func theNextDeviceTypesNothingAndBothWrite() async throws {
        let one = try TestLibrary(), two = try TestLibrary()
        let (cloud, shared) = (MemoryCloud(), MemorySecrets())
        let phone = try await device(one, cloud, shared: shared)
        #expect(!phone.sync.canJoinICloud)
        let note = try await phone.store.create(title: "Plums", body: "one\n\ntwo\n\nthree")
        try await phone.store.setIcon("🌱")
        try await phone.sync.setUpICloud()
        try await phone.sync.turnOn(phone.space.id, through: #require(phone.sync.iCloud))
        await phone.sync.syncAll()
        #expect(!phone.sync.phraseUnseen)

        let pad = try await device(two, cloud, shared: shared)
        #expect(pad.sync.canJoinICloud)
        try await pad.sync.setUpICloud()
        #expect(pad.sync.phrase == phone.sync.phrase)
        await eventually("the offer") { await pad.sync.syncAll(); await pad.sync.refresh(pad.sync.iCloud!.id); return !pad.sync.offers.isEmpty }
        let offer = try #require(pad.sync.offers.first)
        #expect(offer.space.name == phone.space.name)
        try await pad.sync.bring(offer)
        pad.reloadSpaces()
        let there = try #require(pad.spaces.first { $0.id == phone.space.id })
        #expect(there.icon == "🌱")
        await pad.open(there)
        try await eventually("the note") { await pad.sync.syncAll(); return try await pad.store.recent().first?.node.title == "Plums" }

        // A change of the other device reaches the note that is being written, and both stay.
        let open = NoteModel(route: .note(note.id), app: pad)
        await open.load()
        _ = try await phone.store.update(note.id, body: "one, from the phone\n\ntwo\n\nthree")
        await phone.sync.syncAll()
        open.isEditing = true
        open.body = "one\n\ntwo\n\nthree, from the pad"
        await pad.sync.syncAll()
        await open.load()
        #expect(open.body.hasSuffix("from the pad"))
        await open.save()
        #expect(open.body == "one, from the phone\n\ntwo\n\nthree, from the pad")
    }

    @Test func anErasedOrAnotherAccountStopsUntilThePersonSaysSo() async throws {
        let test = try TestLibrary()
        let (cloud, shared) = (MemoryCloud(), MemorySecrets())
        let store = MemoryStore(cloud)
        let app = try await device(test, cloud, store: store, shared: shared)
        try await app.sync.setUpICloud()
        try await app.sync.turnOn(app.space.id, through: #require(app.sync.iCloud))
        await app.sync.syncAll()
        let other = MemoryCloud()
        await store.signIn("Grace", other)
        await eventually { app.sync.iCloudAsks }
        #expect(app.sync.status(of: app.space.id).needsPerson)
        await app.sync.syncAll()
        #expect(await other.names.isEmpty)
        try await app.sync.startICloudAgain()
        await eventually { if case .upToDate = app.sync.status(of: app.space.id) { await !other.names.isEmpty } else { false } }

        await store.signIn(nil, other)
        await eventually { app.sync.mirrorProblem?.code == "no_account" }
    }

    @Test func anotherPhraseInICloudIsNeverReplaced() async throws {
        let test = try TestLibrary()
        test.library.settings.welcomed = true
        let app = try await AppModel.start(library: test.library, services: .iCloud(MemoryCloud(), secrets: MemorySecrets(newRecoveryPhrase()), shared: MemorySecrets(newRecoveryPhrase())))
        await #expect(throws: SyncProblem("other_phrase")) { try await app.sync.setUpICloud() }
        #expect(!app.sync.isOn)
    }
}
