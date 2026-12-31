import AppKit
import Foundation
@testable import Knode
import SwiftUI
import Testing

/// Draws the main screens, to look at them in each language. With `KNODE_SCREENS` set to a folder
/// the images are kept there; in Spanish, run with `-testLanguage es`:
///
///     TEST_RUNNER_KNODE_SCREENS=/tmp/shots xcodebuild test -scheme Knode \
///         -testLanguage es -only-testing:KnodeTests/ScreensTests
///
/// `TEST_RUNNER_KNODE_SCREENS_DARK=1` draws them in the dark, and `TEST_RUNNER_KNODE_SCREENS_COLORS=ink`
/// in ink and paper.
@MainActor
struct ScreensTests {
    private struct Agents: AgentDirectory {
        func agents() -> [AgentInfo] {
            ["claude-code", "codex"].map { AgentInfo(id: $0, name: $0, kind: $0, createdAt: 0, keys: [], spaces: []) }
        }
        func setLevel(_ level: GrantLevel, for agent: String, in space: URL) {}
        func revoke(_ agent: String) {}
    }

    private static let sources = #"""
    [{"id": "apple-mail", "name": "Apple Mail", "kind": "connector", "reads": "The mail of every account", "permissions": ["full-disk-access"], "container": "mailbox", "state": "idle", "last_items": 3, "items": 1204, "last_run": 1792489800000, "setting": {"on": true, "history": "from-today", "connected_at": 1792489800000, "since": 1792454400000}},
     {"id": "voice-memos", "name": "Voice Memos", "kind": "connector", "reads": "The recordings of Voice Memos", "permissions": ["full-disk-access"], "container": "folder", "state": "needs-attention", "last_error": {"kind": "permission", "message": "no access", "at": 1792489800000}, "setting": {"on": true, "history": "everything", "connected_at": 1792489800000, "since": 1792454400000}},
     {"id": "calendar", "name": "Calendar", "kind": "connector", "reads": "The events of the calendars", "permissions": ["calendar"], "container": "calendar", "state": "off"},
     {"id": "gmail", "name": "Gmail", "kind": "connector", "reads": "The mail of your Google account", "permissions": ["sign-in", "network"], "state": "off"},
     {"id": "granola", "name": "Granola", "kind": "connector", "reads": "The meetings recorded with Granola", "permissions": ["sign-in", "network"], "container": "folder", "state": "off"}]
    """#

    /// What `knode connect --check --json` prints before there is a space.
    private static let check = #"""
    {"agent": "claude-code", "name": "claude-code", "ok": false, "notes": [], "problems": [{"code": "no_space", "message": "Knode has no default space, and the agent's settings name none: it can see nothing. `knode init <name>` creates one.",
     "notice": {"key": "check.no_space.none", "message": "Knode has no default space, and the agent's settings name none: it can see nothing. `knode init <name>` creates one."}}]}
    """#

    private static let agents = #"""
    {"agents": [{"agent": "claude-code", "title": "Claude Code", "detected": true, "connected": true, "can_connect": true},
     {"agent": "codex", "title": "Codex", "detected": true, "connected": false, "can_connect": true}]}
    """#

    /// Stands in for the `knode` command, so nothing of this Mac is read.
    private static func knode(_ arguments: [String]) -> String {
        if arguments == FoundNotes.arguments { return FirstRunTests.found }
        if arguments == ProjectsCheck.arguments { return projects }
        return arguments.contains("--list") ? agents : check
    }

    /// The project check, with the space the screens open in place of the one of the tests.
    private static var projects = FirstRunTests.report

    /// Draws a sheet over the main window at the size it opens with, and checks that all of the
    /// sheet is inside, there and in a much shorter window: its title and its buttons, which do
    /// not scroll, are then too.
    private func fits(_ name: String, in all: Everything, @ViewBuilder content: () -> some View) async throws {
        let width: CGFloat = 1200
        for height: CGFloat in [760, 560] {
            Self.shown = .zero
            let sheet = content().onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { Self.shown = $0 }
            try await Screens.renderLoaded("\(name)-\(Int(height))", width: width, height: height) {
                all(Color.clear.kSheet(isPresented: .constant(true), width: nil) { sheet })
            }
            #expect(Self.shown.height > 200, "\(name) in \(height): \(Self.shown)")
            #expect(Self.shown.minY >= 0 && Self.shown.maxY <= height, "\(name) in \(height): \(Self.shown)")
        }
    }

    /// Where the sheet `fits` looks at is.
    private static var shown = CGRect.zero

    /// Everything the screens read from the environment, over fakes.
    @MainActor private struct Everything {
        let folder: URL
        let model: AppModel
        let agents = AgentsModel(directory: Agents(), command: { KnodeCommand(executable: URL(filePath: "/usr/bin/false")) }, startService: {}, remote: { [] })
        let sources: SourcesModel
        let index: SearchIndexModel
        let service: ServiceMonitor
        let recordings = RecordingsProcessor(store: RoutingSpaceStore(), transcriber: DeviceTranscriber(models: { nil }), summarizer: FoundationModelsSummarizer(), spaceURLs: { [] })
        let speech: SpeechModelStore
        let photos = PhotosProcessor(store: RoutingSpaceStore(), reader: FakePhotoReader(), spaceURLs: { [] })
        let recording: RecordingController
        let media: MediaImporter
        let defaults: UserDefaults

        init() throws {
            folder = FileManager.default.temporaryDirectory.appending(path: "KnodeScreens-\(UUID().uuidString)", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            let home = KnodeHome(url: folder)
            sources = SourcesModel(client: FakeSourcesClient(try ServiceConnection.decoder.decode([SourceStatus].self, from: Data(ScreensTests.sources.utf8))))
            index = SearchIndexModel(service: ServiceSearchIndex(socketURL: home.socketURL), settings: MemoryKnodeSettings())
            service = ServiceMonitor(socketURL: home.socketURL, launchAgentURL: folder.appending(path: "agent.plist"),
                                     command: { KnodeCommand(executable: URL(filePath: "/usr/bin/false")) })
            speech = SpeechModelStore(folder: home.speechModels, voices: SpeechModelStore(model: .voices, folder: home.speechModels))
            recording = RecordingController(recorder: FakeRecorder(), sink: StoreRecordingSink(store: RoutingSpaceStore()), processor: recordings,
                                            consent: MemoryRecordingConsentStore(hasAcknowledged: false), unsaved: UnsavedRecordingStore(home: home))
            media = MediaImporter(store: RoutingSpaceStore()) { _, _ in }
            defaults = try #require(UserDefaults(suiteName: folder.lastPathComponent))
            model = AppModel(store: PreviewSpaceStore(), library: SpaceLibrary(defaults: defaults), searchDelay: .zero, saveDelay: .seconds(60))
            // Or the main window opens the guided start over what is drawn.
            defaults.set(true, forKey: "didOfferGuidedOnboarding")
            defaults.set(ProcessInfo.processInfo.environment["KNODE_SCREENS_COLORS"], forKey: KColors.key)
        }

        func callAsFunction(_ content: some View) -> some View {
            content.environment(model).environment(agents).environment(sources).environment(index).environment(service)
                .environment(recordings).environment(speech).environment(recording).environment(media).environment(photos).defaultAppStorage(defaults)
                .environment(\.runKnode, ScreensTests.knode)
        }

        /// A space on this Mac, open, with its sources read.
        func openWork() async throws {
            let work = folder.appending(path: "Work.knode", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: work, withIntermediateDirectories: true)
            await model.createSpace(at: work)
            await sources.select(model.sidebarSpaces.first?.url)
            #expect(sources.sources.count == 5)
        }

        func clean() {
            defaults.removePersistentDomain(forName: folder.lastPathComponent)
            try? FileManager.default.removeItem(at: folder)
        }
    }

    @Test func theMainWindow() async throws {
        let all = try Everything()
        defer { all.clean() }
        try await Screens.renderLoaded("main-empty", width: 1200, height: 760) { all(ContentView()) }
        await all.model.openExampleSpace()
        try await Screens.renderLoaded("main-home", width: 1200, height: 760) { all(ContentView()) }
        all.model.togglePalette()
        try await Screens.renderLoaded("main-palette", width: 1200, height: 760) { all(ContentView()) }
        all.model.togglePalette()
        await all.model.openNode(all.model.nodes.first?.id)
        try await Screens.renderLoaded("main", width: 1200, height: 760) { all(ContentView()) }
        all.model.isShowingLinks = true
        try await Screens.renderLoaded("main-links", width: 1000, height: 700) { all(ContentView()) }
        all.model.isShowingLinks = false
        all.model.isShowingHistory = true
        try await Screens.renderLoaded("main-history", width: 1000, height: 700) { all(ContentView()) }
        all.model.mode = .graph
        try await Screens.renderLoaded("main-graph", width: 1200, height: 760) { all(ContentView()) }
    }

    /// A space other people have: its sign, who wrote what, and what a reader sees.
    @Test func aSharedSpace() async throws {
        let all = try Everything()
        defer { all.clean() }
        try await all.openWork()
        let work = try #require(all.model.sidebarSpaces.first?.url)
        let bench = SyncBench()
        all.model.sync = bench.sync
        await all.model.createNode()
        all.model.editor?.title = "Plan"
        all.model.editor?.body = "Tomatoes in **March**, basil in May."
        await all.model.editor?.save()

        bench.client.current.carriers = [SyncCarrier(id: "c1", kind: "cloud", url: "https://knode.example.com", account: "ada", device: "d1")]
        bench.client.current.spaces = [FakeSync.synced(work, carrier: "c1", state: "offline")]
        bench.client.current.spaces[0].peopleWaiting = 1
        bench.client.teams[work.lastPathComponent] = FakeSync.team()
        bench.client.signer = "Grace"
        await bench.sync.loadDetails()
        all.model.isShowingHistory = true
        try await Screens.renderLoaded("shared-history", width: 1100, height: 700) { all(ContentView()) }
        all.model.isShowingHistory = false
        all.model.sheet = .sync(work)
        try Screens.render("shared-sheet", width: 1100, height: 760) { all(ContentView()) }
        all.model.sheet = nil
        SettingsTab.select(.spaces, in: all.defaults)
        try Screens.render("shared-settings", width: 860, height: 1300) { all(SettingsView()) }

        bench.client.current.spaces = [FakeSync.synced(work, carrier: "c1", role: "reader")]
        await bench.sync.refresh()
        #expect(all.model.isReadOnly && all.model.writableSpaces.isEmpty)
        try Screens.render("shared-reader", width: 1100, height: 700) { all(ContentView()) }
        await bench.clean()
    }

    @Test func theSettings() async throws {
        let all = try Everything()
        defer { all.clean() }
        try await all.openWork()
        let bench = SyncBench()
        await bench.sync.refresh()
        all.model.sync = bench.sync
        all.model.devices = DevicesModel(client: FakeDevices(), sync: bench.sync)
        // `RemoteAccessTests` draws remote access, over a fake.
        for tab in SettingsTab.allCases where tab != .remote {
            SettingsTab.select(tab, in: all.defaults)
            try await Screens.renderLoaded("settings-\(tab.rawValue)", width: 860, height: 680) { all(SettingsView()) }
        }
    }

    @Test func theSheets() async throws {
        let all = try Everything()
        defer { all.clean() }
        try await fits("onboarding", in: all) { OnboardingSheet(run: Self.knode) }
        try await Screens.renderLoaded("new-space", width: 560, height: 460) { all(NewSpaceSheet()) }
        try await fits("connect-agents", in: all) { ConnectAgentsSheet(run: Self.knode) }
        try await all.openWork()
        let work = try #require(all.model.selectedSpaceURL)
        let site = all.folder.appending(path: "site", directoryHint: .isDirectory)
        let folders = try #require(await all.model.foldersModel(at: work))
        await folders.addFolder(.project, at: site)
        folders.stop()
        Self.projects = FirstRunTests.report.replacingOccurrences(of: "/tmp/Work.knode", with: AgentInfo.canonicalPath(work))
        defer { Self.projects = FirstRunTests.report }
        try await fits("space-folders", in: all) { SpaceFoldersSheet(url: work) }
        try await fits("onboarding-space", in: all) { OnboardingSheet(run: Self.knode) }
        try await Screens.renderLoaded("connect-sources", width: 860, height: 700) { all(ConnectSourcesSheet()) }
        try await Screens.renderLoaded("connect-sources-readers", width: 688, height: 120) {
            SourceReadersRow(readers: ["Claude Code", "Codex"]) {}.padding(24)
        }
        try await Screens.renderLoaded("service-menu", width: 340, height: 520) {
            all(ServiceMenu(monitor: all.service, model: all.model, searchIndex: all.index, recording: all.recording, recordings: all.recordings))
        }
        for source in all.sources.sources.prefix(2) {
            let flow = try #require(all.sources.connectFlow(for: source))
            try await Screens.renderLoaded("connect-\(source.id)", width: 600, height: 620) { ConnectSourceSheet(flow: flow) {}.padding(24) }
        }
    }
}
