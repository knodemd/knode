import SwiftUI
import Testing
@testable import Knode

/// Draws what sync and people show, over a fake, in both appearances.
@MainActor
struct SyncScreensTests {
    private let link = "https://knode.example.com/i/Zm9v#cm9vdA.c2VjcmV0"

    private func item(_ bench: SyncBench, _ name: String) -> SpaceItem {
        SpaceItem(url: bench.space(name), name: name, icon: nil, isDefault: false, isMissing: false, isExample: false)
    }

    private func sheet(_ name: String, height: CGFloat = 460, _ content: some View) throws {
        try Screens.render("sync-\(name)", width: 540, height: height) { KSheetSurface(width: 440) { content } }
    }

    private struct NoAgents: AgentDirectory {
        func agents() -> [AgentInfo] { [] }
        func setLevel(_ level: GrantLevel, for agent: String, in space: URL) {}
        func revoke(_ agent: String) {}
    }

    private func pane(_ name: String, _ bench: SyncBench, _ spaces: [String], height: CGFloat = 760, showsMore: Bool = false) throws {
        try Screens.render("sync-settings-\(name)", width: 660, height: height) {
            DevicesPane(devices: DevicesModel(client: FakeDevices(), sync: bench.sync), spaces: spaces.map { item(bench, $0) }, showsAdvanced: showsMore)
                .environment(AgentsModel(directory: NoAgents(), command: { KnodeCommand(executable: URL(filePath: "/usr/bin/false")) }, startService: {}, remote: { [] }))
        }
    }

    @Test func theSettings() async throws {
        let bench = SyncBench()
        await bench.sync.refresh()
        try pane("start", bench, ["Home", "Work"])

        #expect(await bench.sync.turnOnCloud(for: bench.space("Home")) == .done)
        bench.sync.newPhrase = nil
        let cloud = try #require(bench.sync.cloudCarrier)
        bench.client.there[cloud.id] = [CarriedSpace(id: "s7", carrier: cloud.id, name: "Recipes")]
        bench.client.current.carriers.append(SyncCarrier(id: "c9", kind: "cloud", url: "https://knode.example.com", account: "ada", device: "d1"))
        bench.client.there["c9"] = [CarriedSpace(id: "s9", carrier: "c9", waiting: true), CarriedSpace(id: "s8", carrier: "c9", name: "Garden")]
        bench.client.current.spaces.append(FakeSync.synced(bench.space("Work"), carrier: "c9"))
        bench.client.shared = [SharedNote(id: "s1", carrier: "c9", title: "Plan", space: nil, node: "n1", createdAt: 1_790_000_000, expiresAt: 1_797_000_000)]
        await bench.sync.loadDetails()
        try pane("all", bench, ["Home", "Work", "Notes"], height: 1900, showsMore: true)
        await bench.clean()
    }

    @Test func theSettingsWithoutICloudAndWithoutService() async throws {
        let bench = SyncBench(offersCloud: false)
        await bench.sync.refresh()
        try pane("no-icloud", bench, ["Home"])
        bench.client.stopped = true
        await bench.sync.refresh()
        try pane("no-service", bench, ["Home"], height: 420)
        await bench.clean()
    }

    @Test func aSpaceInEveryState() async throws {
        for state in ["up_to_date", "syncing", "offline", "failed", "gone", "key", "notices", "reader"] {
            let bench = SyncBench()
            let known = ["up_to_date", "syncing", "offline", "failed", "gone"].contains(state)
            bench.onServer(state: known ? state : "up_to_date", role: state == "reader" ? "reader" : "owner")
            bench.client.teams["Work.knode"] = FakeSync.team(state == "reader" ? "reader" : "owner")
            switch state {
            case "offline": bench.client.current.spaces[0].toSend = 3
            case "failed": bench.client.current.spaces[0].errorKind = "sync_limit_reached"
            case "gone": bench.client.current.spaces[0].errorKind = "sync_gone"
            case "key": bench.client.current.spaces[0].keysMissing = [.init(epoch: 2, madeBy: "grace", name: "Grace")]
            case "notices":
                bench.client.current.spaces[0].keptHere = 1
                bench.client.current.spaces[0].keptNotes = [.init(id: "n1", title: "Plan")]
                bench.client.current.spaces[0].missingFiles = 4
            default: break
            }
            await bench.sync.refresh()
            try Screens.render("sync-space-\(state)", width: 600, height: 900) {
                SpaceSyncForm(sync: bench.sync, space: bench.space("Work"), name: "Work").padding(24).frame(maxHeight: .infinity, alignment: .top)
            }
            await bench.clean()
        }
        let bench = SyncBench()
        await bench.sync.refresh()
        try Screens.render("sync-space-none", width: 600, height: 420) {
            SpaceSyncForm(sync: bench.sync, space: bench.space("Work"), name: "Work").padding(24).frame(maxHeight: .infinity, alignment: .top)
        }
        await bench.clean()
    }

    @Test func recentlyDeleted() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "deleted-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: folder) }
        let store = CoreSpaceStore(person: "Ada")
        let space = try await store.createSpace(at: folder.appending(path: "D.knode", directoryHint: .isDirectory), name: "D")
        let plan = try await store.createNode(in: space.id, title: "Plan", body: "Ripe in September.\n\nMake jam.")
        try await store.deleteNode(plan.id, in: space.id)
        var notes = try await store.recentlyDeleted(in: space.id)
        notes.append(RecentlyDeletedNote(id: "copy", title: "Trip to the coast", deletedAt: .now, version: 1, until: .now.addingTimeInterval(30 * 86400)))
        let deleted = RecentlyDeletedModel(spaceID: space.id, store: store, notes: notes)
        await deleted.read(notes[0])
        try sheet("recently-deleted", height: 420, RecentlyDeletedList(deleted: deleted, canWrite: true, syncs: true))
        await deleted.load()
        await deleted.bringBack(deleted.notes[0])
        try sheet("recently-deleted-empty", height: 320, RecentlyDeletedList(deleted: deleted, canWrite: true, syncs: true))
        let copy = notes[1]
        #expect(RecentlyDeletedList.consequences(of: notes[0], syncs: true).contains("30"))
        #expect(!RecentlyDeletedList.consequences(of: notes[0], syncs: false).contains("30"))
        #expect(!RecentlyDeletedList.consequences(of: copy, syncs: true).contains("30"))
    }

    @Test func theNoticeOfANoteErasedElsewhereGoesOnceSeen() async throws {
        let bench = SyncBench()
        bench.onServer(state: "up_to_date", role: "owner")
        bench.client.current.spaces[0].keptNotes = [.init(id: "n1", title: "Plan")]
        await bench.sync.refresh()
        #expect(bench.sync.entry(for: bench.space("Work"))?.keptNotes?.count == 1)
        await bench.sync.keptSeen(["n1"], in: bench.space("Work"))
        #expect(bench.sync.entry(for: bench.space("Work"))?.keptNotes?.isEmpty == true)
        await bench.clean()
    }

    @Test func thePeopleOfASpace() async throws {
        let bench = SyncBench()
        bench.onServer()
        await bench.sync.refresh()
        for (name, role) in [("owner", "owner"), ("editor", "editor")] {
            bench.client.teams["Work.knode"] = FakeSync.team(role)
            bench.client.pending = role == "owner" ? [TeamInvite(id: "i1", role: "reader", createdBy: "ada", expiresAt: 1_797_000_000)] : []
            let team = TeamModel(space: bench.space("Work"), sync: bench.sync)
            await team.load()
            try Screens.render("sync-people-\(name)", width: 600, height: 760) {
                PeopleForm(team: team, name: "Work").padding(24).frame(maxHeight: .infinity, alignment: .top)
            }
        }
        bench.client.teams["Work.knode"] = Team(id: "s1", role: "owner", people: [TeamPerson(account: "ada", name: "Ada", code: "abcd-efgh-ijkl-mnop", role: "owner", you: true)])
        let alone = TeamModel(space: bench.space("Work"), sync: bench.sync)
        await alone.load()
        try Screens.render("sync-people-alone", width: 600, height: 420) {
            PeopleForm(team: alone, name: "Work").padding(24).frame(maxHeight: .infinity, alignment: .top)
        }
        await bench.clean()
    }

    @Test func theSheetsOfSync() async throws {
        let bench = SyncBench()
        await bench.sync.refresh()
        let sync = bench.sync, space = bench.space("Work")
        try sheet("cloud", TurnOnCloudSheet(sync: sync, space: space, close: {}))
        try sheet("cloud-phrase", TurnOnCloudSheet(sync: sync, space: space, close: {}, asksPhrase: true))
        try sheet("server", height: 560, ServerSheet(sync: sync, space: space, hasPhrase: false, close: {}))
        try sheet("server-phrase", height: 560, ServerSheet(sync: sync, space: space, hasPhrase: true, close: {}))
        try sheet("folder", FolderSheet(sync: sync, folder: URL(filePath: "/Volumes/Shared/Knode"), hasPhrase: false, close: {}))
        try sheet("keep-phrase", height: 560, KeepPhrase(phrase: SyncModel.NewPhrase(phrase: FakeSync.words, keychainFailed: true), done: {}))
        bench.onServer()
        await sync.refresh()
        try sheet("phrase", height: 560, ShowPhraseSheet(sync: sync, close: {}))
        try sheet("stop-all", height: 560, StopAllSheet(sync: sync, close: {}))
        try sheet("delete-space", DeleteSpaceSheet(sync: sync, space: space, name: "Work", close: {}))
        sync.errorMessage = SyncFailure.placeUnreachable.errorDescription
        try sheet("server-error", height: 560, ServerSheet(sync: sync, space: space, hasPhrase: false, close: {}))
        await bench.clean()
    }

    @Test func theSheetsOfPeople() async throws {
        let bench = SyncBench()
        bench.onServer()
        bench.client.teams["Work.knode"] = FakeSync.team()
        await bench.sync.refresh()
        let team = TeamModel(space: bench.space("Work"), sync: bench.sync)
        await team.load()
        try sheet("invite", height: 520, InviteSheet(team: team, close: {}))
        let made = NewInvite(link: link, invite: TeamInvite(id: "i1", role: "editor", createdBy: "ada", expiresAt: 1_797_000_000), capture: "stopped", pausedSources: ["gmail"])
        try sheet("invite-link", height: 560, InviteSheet(team: team, close: {}, made: made))
        let alan = try #require(team.waiting.first), grace = try #require(team.members.first { $0.account == "grace" })
        try sheet("let-in", height: 560, CompareSheet(team: team, person: alan, purpose: .letIn, close: {}))
        try sheet("pass-on", CompareSheet(team: team, person: grace, purpose: .passOn, close: {}))
        try sheet("share-note", ShareNoteSheet(sync: bench.sync, note: "n1", title: "Plan", space: bench.space("Work"), close: {}))
        try sheet("share-note-link", height: 560, ShareNoteSheet(sync: bench.sync, note: "n1", title: "Plan", space: bench.space("Work"), close: {},
                                                    made: NewNoteLink(id: "s1", link: "https://knode.example.com/s/s1#a2V5")))
        let projects = [ProjectSummary(id: "p1", title: "Orchard", parent: nil, notes: 3, projects: 0)]
        try sheet("share-space", height: 560, ShareSpaceSheet(sync: bench.sync, space: bench.space("Work"), name: "Work", projects: projects, close: {},
                                                              seen: .init(contents: SpaceLinkContents(name: "Work", notes: 12, documents: 0, documentTitles: [], others: 0, leftOut: 340, tooLarge: false, digest: "d12"))))
        await bench.clean()
    }

    @Test func openingAnInvitation() async throws {
        let bench = SyncBench()
        let new = OpenInviteModel(sync: bench.sync)
        try sheet("open-paste", height: 360, OpenInviteSheet(invite: new, close: {}))
        new.link = "https://knode.example.com/i/Zm9v"
        await new.look()
        try sheet("open-bad-link", height: 360, OpenInviteSheet(invite: new, close: {}))
        new.link = link
        await new.look()
        try sheet("open-new-server", OpenInviteSheet(invite: new, close: {}))
        new.name = "Ada"
        await new.accept()
        try sheet("open-phrase", height: 560, OpenInviteSheet(invite: new, close: {}))
        await bench.clean()

        let known = SyncBench()
        known.onServer()
        known.client.looked = InviteLook(server: "https://knode.example.com", invited: FakeSync.invited())
        await known.sync.refresh()
        let invite = OpenInviteModel(link: link, sync: known.sync)
        await invite.look()
        try sheet("open-invited", OpenInviteSheet(invite: invite, close: {}))
        await invite.accept()
        try sheet("open-waiting", height: 360, OpenInviteSheet(invite: invite, close: {}))
        await known.clean()
    }

    @Test func theListOfSpaces() async throws {
        let bench = SyncBench()
        bench.onServer("Garden")
        let states = [("Home", "up_to_date"), ("Kitchen", "syncing"), ("Orchard", "offline"), ("Studio", "failed"), ("Old", "gone")]
        bench.client.current.spaces[0].peopleWaiting = 1
        bench.client.current.spaces += states.map { FakeSync.synced(bench.space($0.0), carrier: "c1", state: $0.1) }
        await bench.sync.refresh()
        try Screens.render("sync-list", width: 260, height: 320) {
            VStack(spacing: 2) {
                ForEach(["Garden"] + states.map(\.0) + ["Only here"], id: \.self) { SpaceRow(item: item(bench, $0), number: 1, sync: bench.sync) }
            }.padding(12)
        }
        await bench.clean()
    }

    @Test func theSigns() throws {
        let kinds: [SyncSign.Kind] = [.upToDate, .syncing, .offline, .needsYou, .over]
        try Screens.render("sync-signs", width: 320, height: 300) {
            VStack(alignment: .leading, spacing: 12) {
                ForEach(kinds, id: \.self) { kind in
                    let sign = SyncSign(kind: kind, title: "\(kind)", detail: "")
                    HStack { SyncBadge(sign: sign).frame(width: 40); SyncChip(sign: sign) }
                }
                SyncBadge(sign: SyncSign(kind: .upToDate, title: "", detail: ""), peopleWaiting: 2)
            }.padding(24)
        }
    }
}
