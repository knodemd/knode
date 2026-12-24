import Foundation
import KnodeCloudMirror
import KnodeCloudMirrorTesting
import Testing
@testable import Knode

/// A Knode home of its own, with an iCloud in memory.
@MainActor
struct SyncBench {
    let folder: URL
    let client = FakeSync()
    let phrases: FakePhrases
    let store: MemoryStore
    let icloud: MemoryCloud
    let sync: SyncModel

    init(offersCloud: Bool = true, phrases: FakePhrases = FakePhrases(), icloud: MemoryCloud = MemoryCloud()) {
        folder = FileManager.default.temporaryDirectory.appending(path: "KnodeSync-\(UUID().uuidString)", directoryHint: .isDirectory)
        self.phrases = phrases
        self.icloud = icloud
        store = MemoryStore(icloud)
        sync = SyncModel(client: client, cloud: CloudSync(home: KnodeHome(url: folder), store: offersCloud ? store : nil, phrases: phrases))
        let spaces = folder.appending(path: "Spaces", directoryHint: .isDirectory)
        sync.spacesFolder = { spaces }
    }

    func space(_ name: String) -> URL { folder.appending(path: "\(name).knode", directoryHint: .isDirectory) }

    /// Puts something another device made in this iCloud.
    func anotherDeviceSyncs() async throws {
        let file = sync.cloud.folder.appending(path: "spaces/01K83N6V4W5D2XQJ0Y7RZ9T1AB/space.json")
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("{}".utf8).write(to: file)
    }

    func onServer(_ name: String = "Work", state: String = "up_to_date", role: String = "owner") {
        client.current.carriers = [SyncCarrier(id: "c1", kind: "cloud", url: "https://knode.example.com", account: "ada", device: "d1")]
        client.current.account = "ada"
        client.current.code = "abcd-efgh-ijkl-mnop"
        client.kept = FakeSync.words
        client.current.spaces = [FakeSync.synced(space(name), carrier: "c1", state: state, role: role)]
    }

    func clean() async {
        await sync.cloud.stop()
        try? FileManager.default.removeItem(at: folder)
    }
}

@MainActor
struct SyncModelTests {
    // MARK: iCloud

    @Test func theFirstSpaceSetsICloudUpAndKeepsThePhraseInTheKeychain() async {
        let bench = SyncBench()
        #expect(await bench.sync.turnOnCloud(for: bench.space("Work")) == .done)
        #expect(bench.client.calls == ["set_up", "add Work.knode c1"])
        #expect(bench.phrases.kept == FakeSync.words)
        #expect(bench.sync.newPhrase == nil && bench.sync.errorMessage == nil)
        #expect(bench.sync.cloudCarrier?.id == "c1")
        #expect(bench.sync.sign(for: bench.space("Work"))?.kind == .upToDate)
        // One more space only adds it.
        #expect(await bench.sync.turnOnCloud(for: bench.space("Home")) == .done)
        #expect(bench.client.calls.last == "add Home.knode c1" && bench.client.calls.count == 3)
        await bench.clean()
    }

    @Test func aPhraseTheKeychainDoesNotTakeIsShownToThePerson() async {
        let phrases = FakePhrases()
        phrases.fails = true
        let bench = SyncBench(phrases: phrases)
        #expect(await bench.sync.turnOnCloud(for: bench.space("Work")) == .done)
        #expect(bench.sync.newPhrase == .init(phrase: FakeSync.words, keychainFailed: true))
        await bench.clean()
    }

    @Test func aBuildWithoutICloudSaysSo() async {
        let bench = SyncBench(offersCloud: false)
        #expect(!bench.sync.cloud.isOffered)
        await bench.sync.loadDetails()
        #expect(bench.client.calls.isEmpty && bench.sync.errorMessage == nil && bench.sync.state == .loaded)
        await bench.clean()
    }

    @Test func aSecondDeviceOffersTheSpacesByNameAndBringsOne() async throws {
        let bench = SyncBench(phrases: FakePhrases(FakeSync.words))
        try await bench.anotherDeviceSyncs()
        bench.client.there["c1"] = [CarriedSpace(id: "s1", carrier: "c1", name: "Work/../Plans", role: "owner")]
        var listed: [URL] = []
        bench.sync.didBring = { listed.append($0) }
        await bench.sync.loadDetails()
        #expect(bench.client.calls == ["join"])
        #expect(bench.sync.elsewhere.map(\.name) == ["Work/../Plans"])
        let url = try #require(await bench.sync.bring(bench.sync.elsewhere[0]))
        // The name others wrote never leaves the folder of the spaces.
        #expect(url.deletingLastPathComponent().standardizedFileURL == bench.sync.spacesFolder().standardizedFileURL)
        #expect(url.pathExtension == "knode" && listed == [url] && bench.sync.elsewhere.isEmpty)
        await bench.clean()
    }

    @Test func withoutThePhraseItIsAskedForAndCanBeTyped() async throws {
        let bench = SyncBench()
        try await bench.anotherDeviceSyncs()
        #expect(await bench.sync.turnOnCloud(for: bench.space("Work")) == .needsPhrase)
        #expect(bench.client.calls.isEmpty)
        #expect(await bench.sync.turnOnCloud(for: bench.space("Work"), phrase: "three words only") == .failed)
        #expect(bench.sync.errorMessage?.contains("24") == true)
        // One that opens nothing is undone.
        #expect(await bench.sync.turnOnCloud(for: bench.space("Work"), phrase: FakeSync.other) == .failed)
        #expect(bench.sync.errorMessage == SyncFailure.phraseOpensNothing.errorDescription && !bench.sync.isSetUp)
        bench.client.there["c1"] = [CarriedSpace(id: "s1", carrier: "c1", name: "Plans", role: "owner")]
        let numbered = FakeSync.words.split(separator: " ").enumerated().map { "\($0.offset + 1). \($0.element.uppercased())" }.joined(separator: "\n")
        #expect(await bench.sync.turnOnCloud(for: bench.space("Work"), phrase: numbered) == .done)
        #expect(bench.client.kept == FakeSync.words && bench.phrases.kept == FakeSync.words)
        await bench.clean()
    }

    @Test func startingApartIsTheChoiceOfThePerson() async throws {
        let bench = SyncBench()
        try await bench.anotherDeviceSyncs()
        #expect(await bench.sync.turnOnCloud(for: bench.space("Work"), apart: true) == .done)
        #expect(bench.client.calls == ["set_up", "add Work.knode c1"])
        await bench.clean()
    }

    @Test func anotherPhraseInTheKeychainStopsBeforeTouchingAnything() async {
        let bench = SyncBench(phrases: FakePhrases(FakeSync.other))
        bench.onServer()
        await bench.sync.refresh()
        #expect(await bench.sync.turnOnCloud(for: bench.space("Home")) == .failed)
        #expect(bench.sync.errorMessage == SyncFailure.anotherPhrase.errorDescription)
        #expect(!bench.client.calls.contains("set_up") && bench.phrases.kept == FakeSync.other)
        await bench.clean()
    }

    @Test func theFirstTimeNeedsAConnection() async {
        let bench = SyncBench()
        // The store of the tests only says it is offline to a mirror that is running.
        try? await bench.sync.cloud.start()
        await bench.store.setOffline(true)
        #expect(await bench.sync.turnOnCloud(for: bench.space("Work")) == .failed)
        #expect(bench.client.calls.isEmpty)
        await bench.clean()
    }

    @Test func anErasedICloudAsksAndOnlyAYesStartsAgain() async throws {
        let bench = SyncBench()
        #expect(await bench.sync.turnOnCloud(for: bench.space("Work")) == .done)
        try await bench.anotherDeviceSyncs()
        await bench.sync.cloud.syncNow()
        #expect(await !bench.icloud.names.isEmpty)
        await bench.icloud.erase()
        await bench.sync.cloud.syncNow()
        #expect(bench.sync.cloud.asksToStartAgain)
        #expect(bench.sync.sign(for: bench.space("Work"))?.kind == .needsYou)
        #expect(await bench.icloud.names.isEmpty)
        await bench.sync.startCloudAgain()
        await bench.sync.cloud.syncNow()
        #expect(!bench.sync.cloud.asksToStartAgain)
        #expect(await !bench.icloud.names.isEmpty)
        await bench.clean()
    }

    @Test func whoStoppedICloudHereIsNotPutBack() async throws {
        let defaults = try #require(UserDefaults(suiteName: "KnodeSync-\(UUID().uuidString)"))
        let bench = SyncBench(phrases: FakePhrases(FakeSync.words))
        let sync = SyncModel(client: bench.client, cloud: bench.sync.cloud, preferences: defaults)
        try await bench.anotherDeviceSyncs()
        await sync.loadDetails()
        #expect(sync.isSetUp)
        #expect(await sync.stopEverything())
        await sync.loadDetails()
        #expect(!sync.isSetUp)
        await bench.clean()
    }

    // MARK: States

    @Test(arguments: [
        ("up_to_date", SyncSign.Kind.upToDate), ("waiting", .syncing), ("syncing", .syncing), ("offline", .offline),
        ("failed", .needsYou), ("gone", .over), ("incomplete", .upToDate),
    ]) func everyStateHasItsSign(_ state: String, _ kind: SyncSign.Kind) {
        var space = FakeSync.synced(URL(filePath: "/tmp/Work.knode"), carrier: "c1", state: state)
        if state == "gone" { space.errorKind = "sync_space_deleted" }
        let sign = SyncText.sign(of: space, carrier: nil, cloud: nil)
        #expect(sign.kind == kind && !sign.title.isEmpty && !sign.detail.isEmpty)
    }

    @Test func whatIsIncompleteSaysWhy() {
        var space = FakeSync.synced(URL(filePath: "/tmp/Work.knode"), carrier: "c1", state: "incomplete")
        space.missing = 2
        #expect(SyncText.sign(of: space, carrier: nil, cloud: nil).kind == .syncing)
        space.refused = ["wrong signature"]
        #expect(SyncText.sign(of: space, carrier: nil, cloud: nil).kind == .needsYou)
        space.keysMissing = [.init(epoch: 3, madeBy: "grace", name: "Grace")]
        #expect(SyncText.sign(of: space, carrier: nil, cloud: nil).detail.contains("Grace"))
        space.keysMissing = [.init(epoch: 3, madeBy: "grace", name: nil)]
        #expect(!SyncText.sign(of: space, carrier: nil, cloud: nil).detail.contains("grace"))
    }

    @Test func anErrorOfOnePlaceIsOnlyForItsSpaces() async {
        let bench = SyncBench()
        bench.onServer()
        bench.client.current.carriers[0].error = "signed out"
        bench.client.current.carriers[0].errorKind = "sync_signed_out"
        bench.client.current.carriers.append(SyncCarrier(id: "c2", kind: "folder", path: "/tmp/nas"))
        bench.client.current.spaces.append(FakeSync.synced(bench.space("Home"), carrier: "c2"))
        await bench.sync.refresh()
        #expect(bench.sync.sign(for: bench.space("Work"))?.kind == .needsYou)
        #expect(bench.sync.sign(for: bench.space("Home"))?.kind == .upToDate)
        #expect(bench.sync.sign(for: bench.space("Other")) == nil)
        await bench.clean()
    }

    @Test func noticesSayWhatStaysAndWhatIsMissing() {
        var space = FakeSync.synced(URL(filePath: "/tmp/Work.knode"), carrier: "c1")
        #expect(SyncText.notices(of: space).isEmpty)
        space.keptHere = 3
        space.keptNotes = [.init(id: "n1", title: "Plan")]
        space.missingFiles = 2
        space.leftOut = 1
        space.snapshotRefused = "disk full"
        let notices = SyncText.notices(of: space)
        #expect(notices.count == 4)
        #expect(SyncText.erasedElsewhere([.init(id: "n1", title: "Plan"), .init(id: "n2", title: "Trip")]).contains("“Plan” and “Trip”"))
    }

    @Test func theServiceStoppedKeepsWhatWasKnown() async {
        let bench = SyncBench()
        bench.onServer(role: "reader")
        await bench.sync.refresh()
        #expect(bench.sync.isReadOnly(bench.space("Work")))
        bench.client.stopped = true
        await bench.sync.refresh()
        #expect(bench.sync.state == .serviceStopped && bench.sync.isReadOnly(bench.space("Work")))
        await bench.clean()
    }

    // MARK: Errors

    nonisolated static let kinds = [
        "sync_unreachable", "sync_wait", "sync_signed_out", "sync_unknown_account", "sync_invite_required", "sync_no_invitation", "sync_wrong_host",
        "sync_bad_address", "sync_disk_full", "sync_limit_reached", "sync_gone", "sync_space_deleted", "sync_no_carrier", "sync_which_carrier", "sync_carrier_exists",
        "sync_other_phrase", "sync_other_carrier", "sync_not_let_in", "sync_log", "sync_update_needed", "sync_key", "team_no_teams", "team_bad_link", "team_wrong_space",
        "team_already_member", "team_not_member", "team_not_waiting", "team_not_allowed", "team_owners_only", "team_bad_role", "team_last_owner",
        "team_already_owner", "team_too_large", "team_note_too_long", "team_contents_changed", "team_nothing_to_share", "team_wrong_name", "team_owns_shared", "read_only_space",
    ]

    @Test(arguments: kinds) func everyErrorIsSaidInPlainWords(_ kind: String) throws {
        let core = "the carrier has a wrong epoch in its log"
        let spanish = try #require(Bundle.main.path(forResource: "es", ofType: "lproj").flatMap(Bundle.init(path:)))
        let english = try #require(Bundle.main.path(forResource: "en", ofType: "lproj").flatMap(Bundle.init(path:)))
        let said = [spanish, english].map { CoreText.text("error.\(kind)", fallback: core, bundle: $0) }
        #expect(said[0] != said[1])
        for text in said {
            #expect(text != core)
            for word in ["carrier", "epoch", "end-to-end", "engine", " log ", "·"] { #expect(!text.localizedCaseInsensitiveContains(word), "\(text)") }
        }
    }

    @Test func anErrorIsShownAndTheNextCallClearsIt() async {
        let bench = SyncBench()
        bench.onServer()
        await bench.sync.refresh()
        bench.client.failures["add"] = FakeSync.failure("sync_other_carrier")
        #expect(await !bench.sync.add(bench.space("Home"), to: "c1"))
        #expect(bench.sync.errorMessage?.isEmpty == false)
        #expect(await bench.sync.add(bench.space("Home"), to: "c1"))
        #expect(bench.sync.errorMessage == nil)
        await bench.clean()
    }

    @Test func deletingRefusesWhatWouldBeLostUntilThePersonGoesOn() async {
        let bench = SyncBench()
        bench.onServer("Garden")
        await bench.sync.refresh()
        let server = bench.sync.servers[0]
        bench.client.failures["delete_space"] = FakeSync.failure("team_files_missing")
        #expect(await !bench.sync.deleteSpace(bench.space("Garden"), typed: "Garden"))
        #expect(bench.sync.wouldLose && bench.sync.errorMessage != nil)
        #expect(await bench.sync.deleteSpace(bench.space("Garden"), typed: "Garden", anyway: true))
        #expect(!bench.sync.wouldLose && bench.client.calls.contains("delete_space Garden anyway"))
        bench.client.failures["delete_account"] = FakeSync.failure("team_spaces_missing")
        #expect(await !bench.sync.deleteAccount(on: server))
        #expect(bench.sync.wouldLose && bench.sync.isSetUp)
        #expect(await bench.sync.deleteAccount(on: server, anyway: true))
        #expect(!bench.sync.isSetUp)
        await bench.clean()
    }

    @Test func onlyStoppingForgetsThePhrase() async {
        let bench = SyncBench()
        #expect(await bench.sync.use(.server("https://knode.example.com"), name: "Ada"))
        #expect(await bench.sync.removeCarrier(bench.sync.servers[0]))
        #expect(!bench.sync.isSetUp && bench.sync.status.phraseKept == true && bench.client.kept == FakeSync.words)
        #expect(await !bench.sync.use(.server("https://knode.example.com"), phrase: FakeSync.other))
        #expect(bench.client.kept == FakeSync.words)
        #expect(await bench.sync.stopEverything())
        #expect(bench.client.kept == nil && bench.sync.status.phraseKept == nil)
        await bench.clean()
    }

    @Test func anAccountThatOwnsSharedSpacesNamesThem() async {
        let bench = SyncBench()
        bench.onServer("Garden")
        bench.client.teams["Garden.knode"] = FakeSync.team()
        await bench.sync.refresh()
        bench.client.failures["delete_account"] = FakeSync.failure("team_owns_shared")
        #expect(await !bench.sync.deleteAccount(on: bench.sync.servers[0]))
        #expect(bench.sync.errorMessage?.contains("Garden") == true)
        #expect(await bench.sync.deleteAccount(on: bench.sync.servers[0]))
        #expect(!bench.sync.isSetUp)
        await bench.clean()
    }

    // MARK: Servers

    @Test func aServerIsSetUpWithANameAndShowsTheFirstPhrase() async {
        let bench = SyncBench()
        #expect(await bench.sync.use(.server("https://knode.example.com"), name: " Ada ", invite: ""))
        #expect(bench.client.calls == ["set_up Ada"])
        #expect(bench.sync.newPhrase?.phrase == FakeSync.words && bench.sync.newPhrase?.keychainFailed == false)
        #expect(bench.sync.servers.map(bench.sync.placeName) == ["knode.example.com"])
        bench.sync.newPhrase = nil
        #expect(await bench.sync.use(.server("https://two.example.com"), name: "Ada"))
        #expect(bench.sync.newPhrase == nil)
        await bench.clean()
    }

    @Test func detailsOfAServerThatOffersNoLinks() async {
        let bench = SyncBench()
        bench.onServer()
        bench.client.failures["shared"] = FakeSync.failure("sync_not_found")
        await bench.sync.loadDetails()
        #expect(bench.sync.devices["c1"]?.count == 2 && bench.sync.names["c1"] == "Ada")
        #expect(bench.sync.sharesNotes.isEmpty)
        bench.client.failures = [:]
        await bench.sync.loadSharedNotes()
        #expect(bench.sync.sharesNotes == ["c1"])
        let link = await bench.sync.share("n1", in: bench.space("Work"), days: 7, through: "c1")
        #expect(link?.link.contains("#") == true && bench.sync.sharedNotes.map(\.node) == ["n1"])
        #expect(bench.client.calls.contains("share n1 604800 c1"))
        await bench.sync.stopSharing(bench.sync.sharedNotes[0])
        #expect(bench.sync.sharedNotes.isEmpty)
        let shows = await bench.sync.previewLink(to: bench.space("Work"), project: nil, everything: false)!
        let whole = await bench.sync.share(bench.space("Work"), project: nil, everything: false, contents: shows, days: nil, through: "c1")
        #expect(whole != nil && bench.client.calls.contains("share_space all false d12 always c1"))
        #expect(bench.sync.links(of: bench.space("Work")).map(\.shows) == ["space"])
        #expect(bench.sync.links(of: bench.space("Home")).isEmpty)
        let left = await bench.sync.links(showing: "n1", in: bench.space("Work"))
        #expect(await bench.sync.stopSharing(left) && bench.sync.sharedNotes.isEmpty)
        await bench.sync.signOut(bench.client.machines[1], of: "c1")
        #expect(bench.sync.devices["c1"]?.map(\.name) == ["Mac"])
        await bench.sync.rename(to: "Ada L", in: "c1")
        #expect(bench.sync.names["c1"] == "Ada L")
        await bench.clean()
    }

    @Test func aServerThatGoesSaysWhichLinksGoOn() async {
        let bench = SyncBench()
        bench.onServer()
        bench.client.shared = [SharedNote(id: "s1", carrier: "c1", shows: "note", title: "Plan", createdAt: 1),
                               SharedNote(id: "s2", carrier: "c1", createdAt: 1)]
        await bench.sync.refresh()
        let server = bench.sync.servers[0]
        // One that cannot be ended keeps the server, and says why.
        bench.client.failures["stop_sharing"] = FakeSync.failure("sync_unreachable")
        #expect(await !bench.sync.removeCarrier(server, endingLinks: true))
        #expect(bench.sync.errorMessage != nil && bench.sync.isSetUp && bench.sync.linksLeft == 0)
        #expect(!bench.client.calls.contains("remove_carrier c1"))
        // The one of another device is not for this Mac to end.
        bench.client.failures = [:]
        bench.client.current.carriers[0].links = 1
        await bench.sync.refresh()
        #expect(bench.sync.linksWorking == 1)
        #expect(await bench.sync.stopEverything(endingLinks: true))
        #expect(bench.client.calls.contains("stop_sharing s1") && !bench.client.calls.contains("stop_sharing s2"))
        #expect(bench.sync.linksLeft == 1)
        await bench.clean()
    }

    @Test func aLinkOfAServerThatIsAwayIsStillListed() throws {
        let json = #"{"id":"s1","carrier":"c1","title":"Plan","over":"ending","created_at":1,"unchecked":"it cannot be reached"}"#
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let link = try decoder.decode(SharedNote.self, from: Data(json.utf8))
        #expect(link.unchecked != nil && link.over == "ending")
        #expect(LinksThatStay.warning(3).contains("3 "))
    }

    @Test func aLinkSaysWhatItShows() {
        var contents = SpaceLinkContents(name: "Work", notes: 12, documents: 0, documentTitles: [], others: 0, leftOut: 3, tooLarge: false, digest: "d")
        let written = ShareSpaceSheet.says(contents)
        #expect(written.contains("12 ") && written.contains("3 ") && !written.contains("“"))
        contents.notes = 20
        contents.documents = 7
        contents.documentTitles = ["Bank statement"]
        contents.others = 1
        contents.leftOut = 0
        let all = ShareSpaceSheet.says(contents)
        #expect(all.contains("12 ") && all.contains("7 ") && all.contains("“Bank statement”") && all.contains("6 "))
    }

    @Test func oneServerThatDoesNotAnswerHidesNoOther() async {
        let bench = SyncBench()
        bench.onServer()
        bench.client.current.carriers.append(SyncCarrier(id: "c2", kind: "cloud", url: "https://two.example.com"))
        bench.client.failures["spaces c1"] = FakeSync.failure("sync_unreachable")
        bench.client.there["c2"] = [CarriedSpace(id: "s2", carrier: "c2", name: "Garden", role: "editor"),
                                    CarriedSpace(id: "s3", carrier: "c2", error: "bad")]
        await bench.sync.refresh()
        await bench.sync.refreshCarried()
        #expect(bench.sync.elsewhere.map(\.name) == ["Garden"] && bench.sync.carriedErrors.keys.sorted() == ["c1"])
        await bench.clean()
    }

    // MARK: People

    private func team(_ role: String, _ bench: SyncBench) async -> TeamModel {
        bench.onServer(role: role)
        bench.client.teams["Work.knode"] = FakeSync.team(role)
        await bench.sync.refresh()
        let team = TeamModel(space: bench.space("Work"), sync: bench.sync)
        await team.load()
        return team
    }

    @Test func ownersComeFirstAndEachRoleMayDoItsPart() async {
        let bench = SyncBench()
        let owner = await team("owner", bench)
        #expect(owner.members.map(\.name) == ["Ada", "Grace", "Zoe"] && owner.waiting.map(\.name) == ["Alan"])
        #expect(owner.members.filter(owner.canChange).map(\.name) == ["Grace", "Zoe"])
        #expect(!owner.canLeave && owner.mine.gives == [.reader, .editor, .admin])
        let admin = await team("admin", bench)
        #expect(admin.members.filter(admin.canChange).map(\.name) == ["Zoe"] && admin.canLeave && admin.mine.gives == [.reader, .editor])
        for role in ["editor", "reader"] {
            let other = await team(role, bench)
            #expect(!other.members.contains(where: other.canChange) && other.canLeave && other.mine.gives.isEmpty)
        }
        await bench.clean()
    }

    @Test func aPersonIsInvitedLetInRefusedAndTakenOut() async throws {
        let bench = SyncBench()
        let team = await team("owner", bench)
        let made = try #require(await team.invite(role: .editor, days: 7))
        #expect(made.link.contains("#") && team.invites.count == 1)
        await team.cancel(made.invite)
        #expect(team.invites.isEmpty)
        let alan = team.waiting[0]
        #expect(await !team.letIn(alan, as: .owner))
        #expect(await team.letIn(alan, as: .reader))
        #expect(team.waiting.isEmpty && team.members.first { $0.account == "alan" }?.person == .reader)
        #expect(await team.setRole(.editor, of: alan))
        await team.remove(alan)
        #expect(!team.members.contains { $0.account == "alan" })
        let grace = try #require(team.members.first { $0.name == "Grace" })
        #expect(await team.passOn(to: grace))
        #expect(team.mine == .admin && team.canLeave)
        await team.changeKey()
        #expect(bench.client.calls == ["invite editor 604800", "cancel_invite i1", "let_in alan reader", "set_role alan editor",
                                       "remove_person alan", "pass grace", "change_key"])
        await bench.clean()
    }

    @Test func refusingTakesThemOffTheList() async {
        let bench = SyncBench()
        let team = await team("admin", bench)
        #expect(await !team.letIn(team.waiting[0], as: .admin))
        await team.refuse(team.waiting[0])
        #expect(team.waiting.isEmpty && bench.client.calls == ["refuse alan"])
        bench.client.failures["set_role"] = FakeSync.failure("team_owners_only")
        #expect(await !team.setRole(.reader, of: team.members[1]))
        #expect(team.errorMessage != nil)
        await bench.clean()
    }

    @Test func twoPeopleWithOneNameAndNoNameShowTheirCode() async {
        let bench = SyncBench()
        var people = FakeSync.team()
        people.people[0].name = "Grace"
        people.people[3].name = ""
        bench.client.teams["Work.knode"] = people
        bench.onServer()
        let team = TeamModel(space: bench.space("Work"), sync: bench.sync)
        await team.load()
        #expect(team.members.filter(team.isAmbiguous).count == 2)
        #expect(team.waiting[0].title == "2345-6723-4567-2345")
        await bench.clean()
    }

    @Test func aFolderHasNoPeopleAndLosingTheServiceIsSaid() async {
        let bench = SyncBench()
        let team = TeamModel(space: bench.space("Work"), sync: bench.sync)
        await team.load()
        #expect(team.team == nil && team.errorMessage != nil)
        bench.client.stopped = true
        await team.load()
        #expect(team.state == .serviceStopped)
        await bench.clean()
    }

    // MARK: Invitations

    @Test func theLinkIsReadInEveryForm() {
        let link = "https://knode.example.com/i/Zm9v#cm9vdA.c2VjcmV0"
        #expect(OpenInviteModel.link(in: "  \(link)\n") == link)
        #expect(OpenInviteModel.link(in: "knode:\(link)") == link)
        #expect(OpenInviteModel.link(in: "knode://knode.example.com/i/Zm9v#cm9vdA.c2VjcmV0") == link)
        #expect(OpenInviteModel.link(in: "https://knode.example.com/i/Zm9v") == nil)
        #expect(OpenInviteModel.link(in: "hello") == nil)
    }

    @Test func aNewServerAsksForANameShowsThePhraseAndWaits() async {
        let bench = SyncBench()
        let invite = OpenInviteModel(link: "https://knode.example.com/i/Zm9v#cm9vdA.c2VjcmV0", sync: bench.sync)
        await invite.look()
        #expect(invite.step == .newServer("knode.example.com"))
        await invite.accept()
        #expect(bench.client.calls == ["look"], "nothing without a name")
        invite.name = "Alan"
        await invite.accept()
        #expect(invite.step == .phrase(FakeSync.words) && invite.link.isEmpty)
        await invite.keptPhrase()
        #expect(invite.step == .waiting && bench.sync.elsewhere.first?.canBring == false)
        bench.client.there["c1"] = [CarriedSpace(id: "s9", carrier: "c1", name: "Garden", role: "editor")]
        await invite.check()
        #expect(invite.step == .ready(CarriedSpace(id: "s9", carrier: "c1", name: "Garden", role: "editor")))
        await invite.bring()
        guard case .brought(let url) = invite.step else { Issue.record("not brought"); return }
        #expect(url.lastPathComponent == "Garden.knode")
        await bench.clean()
    }

    @Test func aKnownServerSaysWhoInvitesAndANoIsSaid() async {
        let bench = SyncBench()
        bench.onServer()
        await bench.sync.refresh()
        bench.client.looked.invited = FakeSync.invited()
        let invite = OpenInviteModel(link: "https://knode.example.com/i/Zm9v#cm9vdA.c2VjcmV0", sync: bench.sync)
        await invite.look()
        #expect(invite.step == .invited(FakeSync.invited(), server: "knode.example.com"))
        await invite.accept()
        #expect(invite.step == .waiting)
        bench.client.there["c1"] = [CarriedSpace(id: "s9", carrier: "c1", refused: true)]
        await invite.check()
        #expect(invite.step == .refused)
        await bench.clean()
    }

    @Test(arguments: ["team_bad_link", "sync_no_invitation", "team_wrong_space", "team_already_member"])
    func aLinkThatCannotBeUsedStaysWhereItWas(_ kind: String) async {
        let bench = SyncBench()
        bench.client.failures["look"] = FakeSync.failure(kind)
        let invite = OpenInviteModel(link: "https://knode.example.com/i/Zm9v#cm9vdA.c2VjcmV0", sync: bench.sync)
        await invite.look()
        #expect(invite.step == .paste && invite.errorMessage != nil)
        await bench.clean()
    }

    // MARK: In the app

    @Test func aReaderChangesNothing() async throws {
        let bench = SyncBench()
        let store = PreviewSpaceStore()
        let model = AppModel(store: store, searchDelay: .zero, saveDelay: .zero)
        model.sync = bench.sync
        let url = bench.space("Work")
        await model.createSpace(at: url)
        await model.createNode()
        let count = model.nodes.count
        #expect(!model.isReadOnly && count > 0)
        bench.onServer(role: "reader")
        await bench.sync.refresh()
        #expect(model.isReadOnly && !model.canDeleteNotes && !model.canAttach && !model.canChangeParent)
        await model.createNode()
        await model.createCanvas()
        #expect(model.nodes.count == count && model.errorMessage == nil)
        #expect(await !model.undoLastChange())
        await bench.clean()
    }

    @Test func theHistoryOfASharedSpaceNamesPeople() async throws {
        let store = PreviewSpaceStore()
        let space = try await store.createSpace(at: URL(filePath: "/tmp/history.knode"), name: "Work")
        let node = try await store.createNode(in: space.id, title: "Plan", body: "One")
        let history = NoteHistoryModel(nodeID: node.id, spaceID: space.id, store: store)
        await history.load()
        var version = try #require(history.versions.first)
        #expect(history.author(of: version) == version.author)
        let change = try #require(version.changeID)
        history.signers = { ids in ids.map { ChangeAuthor(change: $0, account: "grace", name: "Grace", you: false) } }
        await history.load()
        #expect(history.authors[change]?.name == "Grace" && history.author(of: version).name == "Grace")
        version.author = Author(kind: .agent, name: "claude-code")
        #expect(history.author(of: version).name.contains("claude-code") && history.author(of: version).name.contains("Grace"))
    }
}
