import Foundation
import Synchronization
import Testing
@testable import Knode

/// Waits until `condition` holds, for at most two seconds.
func eventually(isolation: isolated (any Actor)? = #isolation, _ condition: () async throws -> Bool) async throws -> Bool {
    // Up to 10 s: a busy machine running other tests must not fail a check that only waits.
    for _ in 0..<1000 {
        if try await condition() { return true }
        try await Task.sleep(for: .milliseconds(10))
    }
    return false
}

/// `ServiceConnection`, `ServiceSpaceStore` and `RoutingSpaceStore` against a fake Knode Service.
@Suite(.serialized) final class ServiceSpaceStoreTests {
    let service: FakeKnodeService
    let path = "/tmp/Test.knode"

    init() throws {
        service = try FakeKnodeService()
    }

    deinit {
        service.stop()
    }

    var url: URL { URL(filePath: path, directoryHint: .isDirectory) }

    // MARK: Connection

    @Test func connectionCallsAndDecodes() async throws {
        let connection = try ServiceConnection.connect(to: service.socketURL)
        defer { connection.close() }
        let status = try await connection.call("service.status", as: ServiceMonitor.Status.self)
        #expect(status.version == "0.0.0")
        #expect(status.clients == 1)
        _ = try await connection.call("space.open", ["space": .string(path)], as: ServiceSpaceInfo.self)
        let missing = try await connection.call("node.get", ["space": .string(path), "id": "x"], as: WireNode?.self)
        #expect(missing == nil)
    }

    @Test func connectionAuthenticatesAsTheOwner() async throws {
        // Without an owner token next to the socket, nothing is sent first.
        let plain = try ServiceConnection.connect(to: service.socketURL)
        _ = try await plain.call("service.status", as: ServiceMonitor.Status.self)
        plain.close()
        #expect(service.requests.first == "service.status")

        let token = service.socketURL.deletingLastPathComponent().appending(path: "owner.token")
        try "5f0c\n".write(to: token, atomically: true, encoding: .utf8)
        defer { try? FileManager.default.removeItem(at: token) }
        let connection = try ServiceConnection.connect(to: service.socketURL)
        defer { connection.close() }
        _ = try await connection.call("service.status", as: ServiceMonitor.Status.self)
        #expect(Array(service.requests.suffix(2)) == ["auth", "service.status"])
    }

    @Test func connectionReportsRemoteErrors() async throws {
        let connection = try ServiceConnection.connect(to: service.socketURL)
        defer { connection.close() }
        await #expect(throws: ServiceError.remote(code: -32601, kind: "", message: "no method nope")) {
            _ = try await connection.call("nope", as: Bool.self)
        }
    }

    @Test func anOlderServiceIsReportedAsOutdated() async throws {
        let store = ServiceSpaceStore(socketURL: service.socketURL, person: "Ada")
        let heard = Mutex(false)
        let observer = NotificationCenter.default.addObserver(forName: ServiceMonitor.outdatedNotification, object: nil, queue: nil) { _ in
            heard.withLock { $0 = true }
        }
        defer { NotificationCenter.default.removeObserver(observer) }
        await #expect(throws: SpaceStoreError.serviceOutdated) {
            _ = try await store.call("nope.newer", [:], as: Bool.self)
        }
        #expect(heard.withLock { $0 })
        #expect(SpaceStoreError.serviceOutdated.localizedDescription.hasPrefix("Knode Service is older than this app"))
        #expect(ServiceError.remote(code: -32601, kind: nil, message: "no method").localizedDescription.hasPrefix("Knode Service is older"))
    }

    @Test func comparesServiceVersions() {
        #expect(ServiceMonitor.isVersion("0.3.9", olderThan: "0.4.0"))
        #expect(ServiceMonitor.isVersion("0.4", olderThan: "0.4.1"))
        #expect(!ServiceMonitor.isVersion("0.4.0", olderThan: "0.4"))
        #expect(!ServiceMonitor.isVersion("0.0.0", olderThan: "0.0.0"))
        #expect(!ServiceMonitor.isVersion("1.0.0-beta", olderThan: "0.9.9"))
    }

    @Test func connectingWithoutAServiceFails() {
        #expect(throws: ServiceError.self) {
            _ = try ServiceConnection.connect(to: URL(filePath: "/tmp/kn-none/service.sock"))
        }
    }

    @Test func requestsFailWhenTheServiceStops() async throws {
        let connection = try ServiceConnection.connect(to: service.socketURL)
        _ = try await connection.call("subscribe", as: Bool.self)
        service.stop()
        #expect(try await eventually { connection.isClosed })
        await #expect(throws: ServiceError.disconnected) {
            _ = try await connection.call("service.status", as: ServiceMonitor.Status.self)
        }
    }

    // MARK: Store

    @Test func storeWritesAndReadsThroughTheService() async throws {
        let store = ServiceSpaceStore(socketURL: service.socketURL, person: "Ada")
        #expect(await store.isAvailable())
        let space = try await store.openSpace(at: url)
        #expect(space.name == "Test")

        let node = try await store.createNode(in: space.id, title: "Plan", body: "# Ship\n\nShip v0.1.")
        let stored = try #require(service.node(node.id, in: path))
        #expect(stored.by["actor"] as? String == "Ada")
        #expect(stored.by["kind"] as? String == "person")

        let renamed = try await store.updateNode(node.id, in: space.id, title: "  ", body: "Ship it.")
        #expect(renamed.title == "Plan")
        #expect(renamed.body == "Ship it.")

        let list = try await store.listNodes(in: space.id)
        #expect(list.map(\.title) == ["Plan"])
        #expect(list.first?.excerpt == "Ship it.")

        let hits = try await store.search("plan", in: space.id)
        #expect(hits.first?.excerpt == "Plan")

        // Projects and the notes of one, with their first line.
        service.setProjects([
            ["node": ["id": "P1", "kind": "project", "title": "Org", "created_at": 1, "updated_at": 1, "updated_by": ["kind": "person", "actor": "Ada"]], "notes": 0, "projects": 1],
            ["node": ["id": "P2", "kind": "project", "title": "app", "created_at": 1, "updated_at": 1, "updated_by": ["kind": "person", "actor": "Ada"]], "parent": "P1", "notes": 1, "projects": 0],
        ], notes: ["P2": [node.id]], in: path)
        let projects = try await store.projects(in: space.id)
        #expect(projects.map(\.title) == ["Org", "app"])
        #expect(projects.last?.parent == "P1")
        #expect(projects.last?.notes == 1)
        let notes = try await store.projectNotes("P2", in: space.id)
        #expect(notes.map(\.title) == ["Plan"])
        #expect(notes.first?.excerpt == "Ship it.")

        await #expect(throws: SpaceStoreError.nodeNotFound("01NOPE")) {
            _ = try await store.node("01NOPE", in: space.id)
        }
        await #expect(throws: SpaceStoreError.alreadyExists(url)) {
            _ = try await store.createSpace(at: url, name: "Test")
        }
    }

    @Test func storeSeesChangesMadeByOthers() async throws {
        let store = ServiceSpaceStore(socketURL: service.socketURL, person: "Ada")
        let space = try await store.openSpace(at: url)
        let changes = store.changes()
        let id = service.agentCreatesNode(in: path, title: "From Claude", body: "Remembered.")

        var iterator = changes.makeAsyncIterator()
        let change = await iterator.next()
        #expect(change == SpaceChange(space: space.id, nodeID: id, kind: .create))
        #expect(try await store.listNodes(in: space.id).first?.excerpt == "Remembered.")
    }

    @Test func storeIsUnavailableWithoutAService() async {
        let store = ServiceSpaceStore(socketURL: URL(filePath: "/tmp/kn-none/service.sock"))
        #expect(await store.isAvailable() == false)
        await #expect(throws: ServiceError.self) {
            _ = try await store.openSpace(at: self.url)
        }
    }

    // MARK: Routing

    @Test func routingUsesTheServiceWhenItRuns() async throws {
        let core = CoreSpaceStore(person: "Ada")
        let store = RoutingSpaceStore(service: ServiceSpaceStore(socketURL: service.socketURL, person: "Ada"), core: core)
        let space = try await store.openSpace(at: url)
        #expect(await store.backend(of: space.id) == .service)
        _ = try await store.createNode(in: space.id, title: "Plan", body: "")
        #expect(service.requests.contains("node.create"))
    }

    @Test func routingFallsBackToTheCoreAndMovesBack() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "KnodeTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let spaceURL = folder.appending(path: "Real.knode", directoryHint: .isDirectory)

        // No service: the core in the app holds the space.
        let socket = service.socketURL
        service.stop()
        let core = CoreSpaceStore(person: "Ada")
        let store = RoutingSpaceStore(service: ServiceSpaceStore(socketURL: socket, person: "Ada"), core: core)
        let space = try await store.createSpace(at: spaceURL, name: "Real")
        #expect(await store.backend(of: space.id) == .core)
        _ = try await store.createNode(in: space.id, title: "Offline", body: "Written without the service.")
        #expect(try await store.listNodes(in: space.id).map(\.title) == ["Offline"])
    }

    @Test func routingMovesToTheCoreWhenTheServiceStops() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "KnodeTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let spaceURL = folder.appending(path: "Real.knode", directoryHint: .isDirectory)
        // The space exists on disk, as the real service would have made it.
        let core = CoreSpaceStore(person: "Ada")
        let made = try await core.createSpace(at: spaceURL, name: "Real")
        core.close(made.id)

        let store = RoutingSpaceStore(service: ServiceSpaceStore(socketURL: service.socketURL, person: "Ada"), core: core)
        let changes = store.changes()
        let space = try await store.openSpace(at: spaceURL)
        #expect(await store.backend(of: space.id) == .service)

        service.stop()
        // The list now comes from the core, and the app is told to reload.
        #expect(try await store.listNodes(in: space.id).isEmpty)
        #expect(await store.backend(of: space.id) == .core)
        var iterator = changes.makeAsyncIterator()
        #expect(await iterator.next()?.kind == .reload)
    }

    @Test func historyComesFromTheService() async throws {
        let store = ServiceSpaceStore(socketURL: service.socketURL, person: "Ada")
        let space = try await store.createSpace(at: url, name: "Test")
        let node = try await store.createNode(in: space.id, title: "Plan", body: "One")
        _ = try await store.updateNode(node.id, in: space.id, title: nil, body: "Two")
        let history = try await store.history(of: node.id, in: space.id)
        #expect(history.map(\.operation) == [.update, .create])
        #expect(history.first?.author == Author(kind: .agent, name: "claude-code", session: "5f1c2a"))
        #expect(history.last?.author == Author(kind: .person, name: "Ada"))
        #expect(history.first?.changeID == 2)
        #expect(service.requests.contains("history"))
    }

    @Test func routingRenamesAndSetsTheIconThroughTheService() async throws {
        let core = CoreSpaceStore(person: "Ada")
        let store = RoutingSpaceStore(service: ServiceSpaceStore(socketURL: service.socketURL, person: "Ada"), core: core)
        let space = try await store.openSpace(at: url)
        #expect(await store.backend(of: space.id) == .service)

        let renamed = try await store.renameSpace(space.id, to: "Renamed")
        #expect(renamed.name == "Renamed")
        try await store.setIcon("🧪", of: space.id)
        #expect(try await store.icon(of: space.id) == "🧪")
        try await store.setCaptureEnabled(false, in: space.id)
        #expect(try await store.captureEnabled(in: space.id) == false)
        #expect(service.requests.contains("space.rename"))
        #expect(service.params(of: "settings.set")?["value"] as? String == "off")
        #expect(service.settings(of: path) == ["space.icon": "🧪", "capture.enabled": "off"])
        // The core in the app never opened the space.
        #expect(!core.isOpen(space.id))

        // Opened again through the service, it shows the new name and icon.
        await store.closeSpace(space.id)
        let again = try await store.openSpace(at: url)
        #expect(again.name == "Renamed")
        #expect(again.icon == "🧪")
    }

    // MARK: Overlapping project folders

    @MainActor @Test func overlapsShowOnTheProjectFoldersOfTheirSpace() async throws {
        let store = ServiceSpaceStore(socketURL: service.socketURL, person: "Ada")
        let space = try await store.openSpace(at: url)
        let api = try await store.setFolder(.adding(.project, at: URL(filePath: "/tmp/kn-work/api")), in: space.id)
        let other = try await store.setFolder(.adding(.project, at: URL(filePath: "/tmp/kn-site")), in: space.id)
        let message = "/tmp/kn-work/api is inside /tmp/kn-work, a project folder of \u{201C}Other\u{201D}: conversations held in it go to \u{201C}Test\u{201D} only."
        let elsewhere = "/tmp/kn-site is a project folder of \u{201C}Elsewhere\u{201D} too."
        func folder(_ space: String, _ name: String, _ id: String, _ path: String) -> [String: Any] {
            ["space": space, "space_name": name, "folder": id, "path": path, "capture": true, "space_capture": true]
        }
        service.setOverlaps([
            ["kind": "nested", "outer": folder("/tmp/Other.knode", "Other", "outer", "/tmp/kn-work"),
             "inner": folder(path, "Test", api.id, "/tmp/kn-work/api"), "message": message],
            // The same id in two other spaces is not a folder of this one.
            ["kind": "same", "outer": folder("/tmp/Elsewhere.knode", "Elsewhere", other.id, "/tmp/kn-site"),
             "inner": folder("/tmp/Other.knode", "Other", other.id, "/tmp/kn-site"), "message": elsewhere],
        ])

        let direct = try await store.folderOverlaps(spaces: [url])
        #expect(direct.map(\.kind) == ["nested", "same"])
        #expect(direct.first?.inner.spaceName == "Test")

        let folders = SpaceFoldersModel(space: space, store: store)
        folders.spaceURL = url
        folders.captureSpaces = { [url] in [url, URL(filePath: "/tmp/Other.knode", directoryHint: .isDirectory)] }
        await folders.load()
        folders.stop()
        #expect(service.params(of: "folders.overlaps")?["spaces"] as? [String] == [path, "/tmp/Other.knode"])
        #expect(folders.overlapMessages(for: api) == [message])
        #expect(folders.overlapMessages(for: other).isEmpty)
    }

    @MainActor @Test func noOverlapsWithoutTheSpacesCaptureUses() async throws {
        let store = ServiceSpaceStore(socketURL: service.socketURL, person: "Ada")
        let space = try await store.openSpace(at: url)
        let folders = SpaceFoldersModel(space: space, store: store)
        await folders.load()
        folders.stop()
        #expect(!service.requests.contains("folders.overlaps"))
        #expect(try await store.folderOverlaps(spaces: []).isEmpty)
        // Stores other than Knode Service do not compare spaces.
        #expect(try await PreviewSpaceStore().folderOverlaps(spaces: [url]).isEmpty)
    }

    // MARK: Name, settings and folders through the service

    @Test func storeChangesFoldersThroughTheService() async throws {
        let store = ServiceSpaceStore(socketURL: service.socketURL, person: "Ada")
        let space = try await store.openSpace(at: url)
        #expect(try await store.folders(of: space.id).isEmpty)
        #expect(try await store.captureEnabled(in: space.id))

        let project = FileManager.default.temporaryDirectory.appending(path: "site", directoryHint: .isDirectory)
        var draft = FolderDraft.adding(.project, at: project)
        draft.rules = #"{"exclude":["node_modules/**"],"some_future_key":1}"#
        let added = try await store.setFolder(draft, in: space.id)
        #expect(added.kind == "project" && added.capture)
        #expect(added.path == ServiceSpaceStore.path(of: project))
        #expect(added.project == SpaceFolder.Project(id: "project-site", title: "site", created: true))
        #expect(service.params(of: "folders.set")?["by"] as? [String: String] == ["kind": "person", "actor": "Ada"])

        // Turning capture off keeps the rules as the service wrote them, unknown keys too.
        let off = try await store.setFolder(added.draft(capture: false), in: space.id)
        #expect(off.id == added.id && !off.capture)
        #expect(off.project?.created == false)
        let rules = try #require(service.params(of: "folders.set")?["rules"] as? [String: Any])
        #expect(rules["exclude"] as? [String] == ["node_modules/**"])
        #expect(rules["some_future_key"] as? Int == 1)

        let agent = try await store.setFolder(.adding(.agent, at: URL(filePath: "/tmp/kn-sessions"), agent: "codex"), in: space.id)
        #expect(agent.agent == "codex")
        #expect(agent.isMissing)
        #expect(agent.project == nil)
        await #expect(throws: SpaceStoreError.self) {
            _ = try await store.setFolder(.adding(.agent, at: URL(filePath: "/tmp/kn-sessions")), in: space.id)
        }
        #expect(try await store.folders(of: space.id).map(\.id) == [added.id, agent.id])

        try await store.removeFolder(added.id, from: space.id)
        #expect(try await store.folders(of: space.id).map(\.id) == [agent.id])
    }

    @Test func storeHearsAboutChangesToTheSpace() async throws {
        let store = ServiceSpaceStore(socketURL: service.socketURL, person: "Ada")
        let space = try await store.openSpace(at: url)
        var changes = store.changes().makeAsyncIterator()

        service.otherClientRenames(path, to: "Elsewhere")
        #expect(await changes.next() == SpaceChange(space: space.id, nodeID: nil, kind: .renamed))
        service.otherClientSets("space.icon", to: "🌱", in: path)
        #expect(await changes.next() == SpaceChange(space: space.id, nodeID: nil, kind: .settings))
        service.otherClientAddsFolder("/tmp/kn-project", in: path)
        #expect(await changes.next() == SpaceChange(space: space.id, nodeID: nil, kind: .folders))

        let details = try await store.spaceDetails(space.id)
        #expect(details.name == "Elsewhere")
        #expect(details.icon == "🌱")
        #expect(try await store.folders(of: space.id).map(\.path) == ["/tmp/kn-project"])
    }

    @Test func routingChangesFoldersWithTheCoreWithoutAService() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "KnodeTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let socket = service.socketURL
        service.stop()
        let store = RoutingSpaceStore(service: ServiceSpaceStore(socketURL: socket, person: "Ada"), core: CoreSpaceStore(person: "Ada"))
        let space = try await store.createSpace(at: folder.appending(path: "Real.knode", directoryHint: .isDirectory), name: "Real")
        #expect(await store.backend(of: space.id) == .core)

        let project = folder.appending(path: "site", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        let added = try await store.setFolder(.adding(.project, at: project), in: space.id)
        #expect(!added.isMissing)
        #expect(added.localURL?.standardizedFileURL == project.standardizedFileURL)
        // The core adds the project named after the folder, once.
        let made = try #require(added.project)
        #expect(made.title == "site" && made.created)
        #expect(try await store.projects(in: space.id).map(\.id) == [made.id])
        _ = try await store.setFolder(added.draft(capture: false), in: space.id)
        #expect(try await store.folders(of: space.id).map(\.capture) == [false])
        #expect(try await store.folders(of: space.id).map(\.project?.id) == [made.id])
        try await store.setCaptureEnabled(false, in: space.id)
        #expect(try await store.captureEnabled(in: space.id) == false)
        #expect(try await store.renameSpace(space.id, to: "  Renamed ").name == "Renamed")
        #expect(try await store.spaceDetails(space.id).name == "Renamed")
        try await store.removeFolder(added.id, from: space.id)
        #expect(try await store.folders(of: space.id).isEmpty)
        // The project stays, and adding the folder again takes it back instead of making another.
        #expect(try await store.projects(in: space.id).map(\.id) == [made.id])
        let again = try await store.setFolder(.adding(.project, at: project), in: space.id)
        #expect(again.project == SpaceFolder.Project(id: made.id, title: "site", created: false, heldBefore: true))
        #expect(try await store.projects(in: space.id).count == 1)
        try await store.removeFolder(again.id, from: space.id)

        // A name a title cannot hold still makes the project the sheet promised.
        let old = folder.appending(path: "site [old]", directoryHint: .isDirectory)
        let bracketed = try await store.setFolder(.adding(.project, at: old), in: space.id)
        #expect(bracketed.project?.title == SpaceFolder.projectName(for: old))
        #expect(bracketed.project?.title == "site (old)")
        #expect(try await store.projects(in: space.id).count == 2)
    }

    @MainActor @Test func foldersScreenSaysWhatHappensToTheProject() {
        let made = SpaceFolder.Project(id: "p", title: "site", created: true)
        let found = SpaceFolder.Project(id: "p", title: "site", created: false)
        #expect(SpaceFoldersModel.notice(for: made).hasPrefix("Added the project \u{201C}site\u{201D}."))
        #expect(SpaceFoldersModel.notice(for: found).contains("the project this space already had"))
        let held = SpaceFolder.Project(id: "p", title: "site", alreadyHeld: true)
        #expect(SpaceFoldersModel.notice(for: held) == "This folder already holds the files of \u{201C}site\u{201D}.")
        let own = SpaceFolder.Project(id: "q", title: "site (b)", created: true, passedOver: "site", passedOverFolders: ["~/a/site"])
        #expect(SpaceFoldersModel.notice(for: own).hasPrefix("Added the project \u{201C}site (b)\u{201D}, named after its parent folder too: \u{201C}site\u{201D} already holds the files of ~/a/site."))
        let joined = SpaceFolder.Project(id: "q", title: "site (b)", passedOver: "site", passedOverFolders: ["~/a/site"])
        #expect(SpaceFoldersModel.notice(for: joined) == "This folder holds the files of \u{201C}site (b)\u{201D}, the project this space already had and no folder held before: \u{201C}site\u{201D} already holds the files of ~/a/site.")
        let kept = SpaceFolder.Project(id: "r", title: "site (c)", created: true, passedOver: "site", passedOverFolders: ["~/a/site"], passedOverReleased: true)
        #expect(SpaceFoldersModel.notice(for: kept).hasPrefix("Added the project \u{201C}site (c)\u{201D}, named after its parent folder too: \u{201C}site\u{201D} is kept for ~/a/site, which held it before."))
        let back = SpaceFolder.Project(id: "p", title: "site", heldBefore: true)
        #expect(SpaceFoldersModel.notice(for: back) == "This folder holds the files of \u{201C}site\u{201D} again, as it did before it was removed.")
        let shared = SpaceFolder.Project(id: "p", title: "site", sharedWith: ["~/site"])
        #expect(SpaceFoldersModel.notice(for: shared).hasSuffix("\u{201C}site\u{201D} also holds the files of ~/site."))
        let folder = SpaceFolder(id: "f", kind: "project", path: "~/Developer/site", capture: true, project: found)
        #expect(SpaceFoldersForm.removeMessage(for: folder).hasSuffix("The project \u{201C}site\u{201D} and its notes stay."))
        var notes = folder
        notes.kind = "notes"
        notes.project = nil
        #expect(!SpaceFoldersForm.removeMessage(for: notes).contains("project"))
        #expect(SpaceFolder.projectName(for: URL(filePath: "/Volumes/Work/site", directoryHint: .isDirectory)) == "site")
        #expect(SpaceFolder.projectName(for: URL(filePath: NSHomeDirectory(), directoryHint: .isDirectory)) == nil)
        #expect(SpaceFolder.projectName(for: URL(filePath: "/", directoryHint: .isDirectory)) == nil)
        // The sheet names the project the core makes, brackets and decomposed accents included.
        #expect(SpaceFolder.projectName(for: URL(filePath: "/Volumes/Work/site [old]", directoryHint: .isDirectory)) == "site (old)")
        #expect(SpaceFolder.projectName(for: URL(filePath: "/Volumes/Work/Cafe\u{301}", directoryHint: .isDirectory)) == "Caf\u{e9}")
        #expect(AddProjectSheet.projectExplanation(for: URL(filePath: "/Volumes/Work/site")).contains("\u{201C}site\u{201D}"))
    }

    // MARK: History through the service

    @Test func storeReadsTheChangesOfANote() async throws {
        let store = ServiceSpaceStore(socketURL: service.socketURL, person: "Ada")
        let space = try await store.createSpace(at: url, name: "Test")
        let node = try await store.createNode(in: space.id, title: "Plan", body: "One")
        service.setChanges([
            ["id": 3, "changed_at": 1_792_489_800_300, "changed_by": ["kind": "person", "actor": "Ada"], "action": "undo", "subject": node.id, "undoes": 2, "detail": [String: Any]()],
            ["id": 2, "changed_at": 1_792_489_800_200, "changed_by": ["kind": "agent", "actor": "claude-code", "session": "5f1c"], "action": "node.update", "subject": node.id, "detail": [String: Any]()],
        ], for: node.id)

        let changes = try await store.changes(of: node.id, in: space.id, limit: 50)
        #expect(changes.map(\.id) == [3, 2])
        #expect(changes[0].undoes == 2)
        #expect(changes[0].author == Author(kind: .person, name: "Ada"))
        #expect(changes[1].author == Author(kind: .agent, name: "claude-code", session: "5f1c"))
        #expect(changes[1].action == ChangeRecord.Action.update)
        #expect(service.params(of: "changes")?["subject"] as? String == node.id)
        #expect(service.params(of: "changes")?["limit"] as? Int == 50)
    }

    @Test func storeUndoesThroughTheServiceAndReportsConflicts() async throws {
        let store = ServiceSpaceStore(socketURL: service.socketURL, person: "Ada")
        let space = try await store.createSpace(at: url, name: "Test")
        service.setConflict(undoing: 7, later: [8, 9])

        await #expect(throws: SpaceStoreError.undoConflict(change: 7, later: [8, 9], message: "undoing change 7 would overwrite later changes")) {
            try await store.undo(change: 7, in: space.id, force: false)
        }
        #expect(service.params(of: "undo")?["force"] as? Bool == false)

        try await store.undo(change: 7, in: space.id, force: true)
        let params = try #require(service.params(of: "undo"))
        #expect(params["force"] as? Bool == true)
        #expect(params["change"] as? Int == 7)
        #expect((params["by"] as? [String: Any])?["actor"] as? String == "Ada")
        #expect((params["by"] as? [String: Any])?["kind"] as? String == "person")
    }

    @Test func storeRestoresThroughTheService() async throws {
        let store = ServiceSpaceStore(socketURL: service.socketURL, person: "Ada")
        let space = try await store.createSpace(at: url, name: "Test")
        let node = try await store.createNode(in: space.id, title: "Plan", body: "One")
        let restored = try await store.restore(node.id, to: 1, in: space.id)
        #expect(restored.body == "Restored 1")
        #expect(service.params(of: "restore")?["version"] as? Int == 1)
        await #expect(throws: SpaceStoreError.nodeNotFound("01NOPE")) {
            _ = try await store.restore("01NOPE", to: 1, in: space.id)
        }
    }

    @Test func routingUndoesAndRestoresThroughTheServiceWhenItRuns() async throws {
        let core = CoreSpaceStore(person: "Ada")
        let store = RoutingSpaceStore(service: ServiceSpaceStore(socketURL: service.socketURL, person: "Ada"), core: core)
        #expect(store.person == "Ada")
        let space = try await store.openSpace(at: url)
        let node = try await store.createNode(in: space.id, title: "Plan", body: "One")
        _ = try await store.restore(node.id, to: 1, in: space.id)
        try await store.undo(change: 1, in: space.id, force: false)
        _ = try await store.changes(of: node.id, in: space.id, limit: 10)
        #expect(service.requests.contains("restore"))
        #expect(service.requests.contains("undo"))
        #expect(service.requests.contains("changes"))
        // The core in the app never opened the space.
        #expect(!core.isOpen(space.id))
    }

    @Test func routingUndoesWithTheCoreWithoutAService() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "KnodeTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let socket = service.socketURL
        service.stop()
        let store = RoutingSpaceStore(service: ServiceSpaceStore(socketURL: socket, person: "Ada"), core: CoreSpaceStore(person: "Ada"))
        let space = try await store.createSpace(at: folder.appending(path: "Real.knode", directoryHint: .isDirectory), name: "Real")
        let node = try await store.createNode(in: space.id, title: "Plan", body: "One")
        _ = try await store.updateNode(node.id, in: space.id, title: nil, body: "Two")

        let changes = try await store.changes(of: node.id, in: space.id, limit: 10)
        #expect(changes.map(\.action) == [ChangeRecord.Action.update, ChangeRecord.Action.create])
        try await store.undo(change: changes[0].id, in: space.id, force: false)
        #expect(try await store.node(node.id, in: space.id).body == "One")
        let restored = try await store.restore(node.id, to: try #require(try await store.history(of: node.id, in: space.id).first(where: { $0.body == "Two" })).seq, in: space.id)
        #expect(restored.body == "Two")
    }

    // MARK: App

    @MainActor
    @Test func theSidebarFollowsRenamesAndIconsMadeElsewhere() async throws {
        let store = RoutingSpaceStore(service: ServiceSpaceStore(socketURL: service.socketURL, person: "Ada"), core: CoreSpaceStore(person: "Ada"))
        let model = AppModel(store: store, searchDelay: .zero, saveDelay: .seconds(60))
        await model.openSpace(at: url)
        #expect(model.sidebarSpaces.first?.name == "Test")

        service.otherClientRenames(path, to: "Renamed in the terminal")
        #expect(try await eventually { model.sidebarSpaces.first?.name == "Renamed in the terminal" })
        service.otherClientSets("space.icon", to: "🌱", in: path)
        #expect(try await eventually { model.sidebarSpaces.first?.icon == "🌱" })
    }

    @MainActor
    @Test func theFoldersScreenFollowsChangesMadeElsewhere() async throws {
        let store = RoutingSpaceStore(service: ServiceSpaceStore(socketURL: service.socketURL, person: "Ada"), core: CoreSpaceStore(person: "Ada"))
        let model = AppModel(store: store, searchDelay: .zero, saveDelay: .seconds(60))
        let folders = try #require(await model.foldersModel(at: url))
        defer { folders.stop() }
        await folders.load()
        #expect(folders.isLoaded && folders.folders.isEmpty && folders.captureEnabled)

        service.otherClientAddsFolder("/tmp/kn-project", in: path)
        #expect(try await eventually { folders.folders.map(\.path) == ["/tmp/kn-project"] })
        service.otherClientSets("capture.enabled", to: "off", in: path)
        #expect(try await eventually { !folders.captureEnabled })

        await folders.setCapture(false, for: try #require(folders.folders.first))
        #expect(folders.folders.first?.capture == false)
        await folders.setCaptureEnabled(true)
        #expect(folders.captureEnabled)
        #expect(service.settings(of: path)["capture.enabled"] == nil)
    }

    @MainActor
    @Test func aNewSpaceShowsThatCaptureWaitsUntilItIsTurnedOn() async throws {
        let store = ServiceSpaceStore(socketURL: service.socketURL, person: "Ada")
        let space = try await store.openSpace(at: url)
        service.makeWaitForSetup(path)
        let folders = SpaceFoldersModel(space: space, store: store)
        defer { folders.stop() }
        await folders.load()
        #expect(folders.captureEnabled && folders.captureWaits && !folders.captures)

        await folders.setCaptureEnabled(true)
        #expect(folders.captures && !folders.captureWaits)
    }

    @Test func whatAnAgentReadsArrivesAsActivity() async throws {
        let store = ServiceSpaceStore(socketURL: service.socketURL, person: "Ada")
        let space = try await store.openSpace(at: url)
        let changes = store.changes()
        service.agentReads(["N1", "N2"], in: path)
        var seen: SpaceChange?
        for await change in changes where change.kind == .activity {
            seen = change
            break
        }
        #expect(seen?.space == space.id)
        #expect(seen?.nodes == ["N1", "N2"])
        #expect(seen?.author == Author(kind: .agent, name: "codex"))
    }

    @MainActor
    @Test func theSidebarListsProjectsAndOpensOne() async throws {
        let store = ServiceSpaceStore(socketURL: service.socketURL, person: "Ada")
        let model = AppModel(store: store, searchDelay: .zero, saveDelay: .seconds(60))
        await model.openSpace(at: url)
        let id = service.agentCreatesNode(in: path, title: "Status", body: "Deployed.")
        service.setProjects([
            ["node": ["id": "P1", "kind": "project", "title": "harbor", "created_at": 1, "updated_at": 1, "updated_by": ["kind": "person", "actor": "Ada"]], "notes": 1, "projects": 0],
        ], notes: ["P1": [id]], in: path)
        await model.reload()
        // Through the app's store, as the window uses it, not the service store directly.
        #expect(model.projects.map(\.title) == ["harbor"])
        #expect(model.showsProjects)
        await model.selectProject("P1")
        #expect(model.selectedProject?.title == "harbor")
        #expect(model.projectNotes.map(\.title) == ["Status"])
        model.listMode = .recent
        #expect(!model.showsProjects)
    }

    @MainActor
    @Test func theListFollowsAnAgentsWrites() async throws {
        let store = ServiceSpaceStore(socketURL: service.socketURL, person: "Ada")
        let model = AppModel(store: store, searchDelay: .zero, saveDelay: .seconds(60))
        await model.openSpace(at: url)
        #expect(model.nodes.isEmpty)

        let id = service.agentCreatesNode(in: path, title: "From Claude", body: "First.")
        #expect(try await eventually { model.nodes.map(\.id) == [id] })

        await model.openNode(id)
        #expect(model.editor?.body == "First.")
        service.agentUpdatesNode(id, in: path, body: "Second.")
        #expect(try await eventually { model.editor?.body == "Second." })
    }
}

/// A note imported from a file shows the folder it came from, to tell apart notes of the same name.
@Suite struct ImportedFolderTests {
    @Test func summariesFromTheServiceCarryTheFolder() throws {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let json = #"[{"id":"a","title":"README","updated_at":1,"path":"app/widget/README.md"},{"id":"b","title":"Top","updated_at":1,"path":"Top.md"},{"id":"c","title":"Here","updated_at":1}]"#
        let notes = try decoder.decode([WireSummary].self, from: Data(json.utf8)).map { NodeSummary($0, excerpt: "") }
        #expect(notes.map(\.folder) == ["app/widget", nil, nil])
        #expect(notes[0].path == "app/widget/README.md")
    }
}
