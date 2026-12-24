import Foundation
import Testing
@testable import Knode

/// People and a real server, through real Knode Services. Off unless told where they are:
///
///     TEST_RUNNER_KNODE_E2E=/tmp/run xcodebuild test … -only-testing:KnodeTests/SyncEndToEndTests
///
/// The folder holds `ada`, `grace` and `alan`, the homes of three running services, `grace.pid`, the
/// process of hers, and `server`, a file with the address of a running `knode-cloud`.
@MainActor
@Suite(.enabled(if: ProcessInfo.processInfo.environment["KNODE_E2E"] != nil), .serialized)
struct SyncEndToEndTests {
    private struct Person {
        let sync: SyncModel
        let store: ServiceSpaceStore
        let folder: URL

        @MainActor init(_ name: String, in run: URL) {
            let home = KnodeHome(url: run.appending(path: name, directoryHint: .isDirectory))
            sync = SyncModel(client: ServiceSync(socketURL: home.socketURL), cloud: CloudSync(home: home, store: nil, phrases: FakePhrases()))
            store = ServiceSpaceStore(socketURL: home.socketURL, person: name)
            folder = run.appending(path: "\(name)-spaces", directoryHint: .isDirectory)
            let folder = folder
            sync.spacesFolder = { folder }
        }
    }

    private func until(_ what: String, _ seconds: Int = 40, _ done: () async throws -> Bool) async throws {
        for _ in 0..<(seconds * 4) {
            if try await done() { return }
            try await Task.sleep(for: .milliseconds(250))
        }
        Issue.record("never happened: \(what)")
        throw CancellationError()
    }

    @Test func twoPeopleShareASpace() async throws {
        let run = URL(filePath: try #require(ProcessInfo.processInfo.environment["KNODE_E2E"]), directoryHint: .isDirectory)
        let server = try String(contentsOf: run.appending(path: "server"), encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)
        let ada = Person("ada", in: run), grace = Person("grace", in: run)
        for person in [ada, grace] { try FileManager.default.createDirectory(at: person.folder, withIntermediateDirectories: true) }

        // Set up, and put a space on the server.
        let work = ada.folder.appending(path: "Garden.knode", directoryHint: .isDirectory)
        let space = try await ada.store.createSpace(at: work, name: "Garden")
        let plan = try await ada.store.createNode(in: space.id, title: "Plan", body: "Tomatoes")
        await ada.sync.refresh()
        #expect(ada.sync.state == .loaded && !ada.sync.isSetUp)
        #expect(await ada.sync.use(.server(server), name: "Ada"), "\(ada.sync.errorMessage ?? "")")
        #expect(RecoveryPhrase.words(ada.sync.newPhrase?.phrase ?? "").count == 24)
        #expect(await ada.sync.add(work, to: ada.sync.servers[0].id), "\(ada.sync.errorMessage ?? "")")
        try await until("up to date") { await ada.sync.refresh(); return ada.sync.sign(for: work)?.kind == .upToDate }

        // Invite, look, accept, and wait to be let in by a device of Ada.
        let team = TeamModel(space: work, sync: ada.sync)
        await team.load()
        #expect(team.mine == .owner && team.members.map(\.name) == ["Ada"])
        let made = try #require(await team.invite(role: .editor, days: 7), "\(team.errorMessage ?? "")")
        let invite = OpenInviteModel(link: "knode:" + made.link, sync: grace.sync)
        await invite.look()
        guard case .newServer = invite.step else { Issue.record("\(invite.step) \(invite.errorMessage ?? "")"); return }
        invite.name = "Grace"
        await invite.accept()
        guard case .phrase = invite.step else { Issue.record("no phrase: \(invite.errorMessage ?? "")"); return }
        await invite.keptPhrase()
        try await until("let in") {
            await invite.check()
            if case .ready(let found) = invite.step { return found.name == "Garden" }
            return false
        }
        await invite.bring()
        guard case .brought(let theirs) = invite.step else { Issue.record("not brought: \(invite.errorMessage ?? "")"); return }

        // Both write, and each reads the other.
        let copy = try await grace.store.openSpace(at: theirs)
        try await until("the plan of Ada") { try await grace.store.listNodes(in: copy.id).contains { $0.id == plan.id } }
        #expect(try await grace.store.captureAsks(in: copy.id))
        _ = try await grace.store.updateNode(plan.id, in: copy.id, title: nil, body: "Tomatoes and basil")
        try await until("what Grace wrote") { try await ada.store.node(plan.id, in: space.id).body == "Tomatoes and basil" }
        let history = NoteHistoryModel(nodeID: plan.id, spaceID: space.id, store: ada.store)
        history.signers = { (try? await ada.sync.client.authors(of: $0, in: work)) ?? [] }
        await history.load()
        #expect(history.latest.map { history.author(of: $0).name } == "Grace")

        // A reader cannot write.
        await team.load()
        let person = try #require(team.members.first { $0.name == "Grace" })
        #expect(await team.setRole(.reader, of: person), "\(team.errorMessage ?? "")")
        try await until("Grace only reads") { await grace.sync.refresh(); return grace.sync.isReadOnly(theirs) }
        await #expect(throws: (any Error).self) { try await grace.store.createNode(in: copy.id, title: "No", body: "") }

        // A link to the note, made, listed and stopped.
        await ada.sync.loadSharedNotes()
        if let place = ada.sync.sharesNotes.first {
            #expect(await ada.sync.share(plan.id, in: work, days: 1, through: place) != nil, "\(ada.sync.errorMessage ?? "")")
            #expect(ada.sync.sharedNotes.map(\.title) == ["Plan"])
            await ada.sync.stopSharing(ada.sync.sharedNotes[0])
            #expect(ada.sync.sharedNotes.isEmpty)
        } else {
            Issue.record("the server offers no links")
        }

        // Taken out: the copy stays, and stops.
        await team.remove(person)
        try await until("Grace is out") { await grace.sync.refresh(); return grace.sync.sign(for: theirs)?.kind == .over }
        #expect(await grace.sync.remove(theirs))
        _ = try await grace.store.createNode(in: copy.id, title: "Mine now", body: "")

        // Someone whose link was cancelled gets no further.
        let second = try #require(await team.invite(role: .reader, days: 1))
        await team.cancel(second.invite)
        let late = OpenInviteModel(link: second.link, sync: grace.sync)
        await late.look()
        #expect(late.step == .paste && late.errorMessage != nil)

        // Deleted for everyone, by its name.
        #expect(await !ada.sync.deleteSpace(work, typed: "Gardn"))
        #expect(await ada.sync.deleteSpace(work, typed: "Garden"), "\(ada.sync.errorMessage ?? "")")
        #expect(FileManager.default.fileExists(atPath: work.path(percentEncoded: false)))
        #expect(await grace.sync.deleteAccount(on: grace.sync.servers[0]), "\(grace.sync.errorMessage ?? "")")
        #expect(!grace.sync.isSetUp)
        #expect(await ada.sync.stopEverything())
    }

    /// Whoever invited is away, so another who runs the space looks at the code: a no, and then a yes.
    @Test func anotherOwnerRefusesAndLetsIn() async throws {
        let run = URL(filePath: try #require(ProcessInfo.processInfo.environment["KNODE_E2E"]), directoryHint: .isDirectory)
        let server = try String(contentsOf: run.appending(path: "server"), encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)
        let service = try #require(pid_t(String(contentsOf: run.appending(path: "grace.pid"), encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)))
        let ada = Person("ada", in: run), grace = Person("grace", in: run), alan = Person("alan", in: run)
        for person in [ada, grace, alan] { try FileManager.default.createDirectory(at: person.folder, withIntermediateDirectories: true) }

        let work = ada.folder.appending(path: "Orchard.knode", directoryHint: .isDirectory)
        _ = try await ada.store.createSpace(at: work, name: "Orchard")
        #expect(await ada.sync.use(.server(server), name: "Ada"), "\(ada.sync.errorMessage ?? "")")
        #expect(await ada.sync.add(work, to: ada.sync.servers[0].id))
        let team = TeamModel(space: work, sync: ada.sync)
        try await until("the team") { await team.load(); return team.mine == .owner }
        let first = try #require(await team.invite(role: .admin, days: 1), "\(team.errorMessage ?? "")")

        let hers = OpenInviteModel(link: first.link, sync: grace.sync)
        await hers.look()
        hers.name = "Grace"
        await hers.accept()
        if case .phrase = hers.step { await hers.keptPhrase() }
        try await until("Grace let in") { await hers.check(); if case .ready = hers.step { return true } else { return false } }
        await hers.bring()
        guard case .brought(let copy) = hers.step else { Issue.record("not brought: \(hers.errorMessage ?? "")"); return }
        let herTeam = TeamModel(space: copy, sync: grace.sync)
        try await until("Grace runs it too") { await grace.sync.refresh(); await herTeam.load(); return herTeam.mine == .admin }
        let links = [try #require(await herTeam.invite(role: .editor, days: 1), "\(herTeam.errorMessage ?? "")"),
                     try #require(await herTeam.invite(role: .editor, days: 1), "\(herTeam.errorMessage ?? "")")]

        kill(service, SIGSTOP)
        defer { kill(service, SIGCONT) }
        for (index, made) in links.enumerated() {
            let invite = OpenInviteModel(link: made.link, sync: alan.sync)
            await invite.look()
            invite.name = "Alan"
            await invite.accept()
            if case .phrase = invite.step { await invite.keptPhrase() }
            #expect(invite.step == .waiting, "\(invite.errorMessage ?? "")")
            try await until("Alan waits") { await team.load(); return !team.waiting.isEmpty }
            let waiting = try #require(team.waiting.first)
            #expect(waiting.name == "Alan" && waiting.code == alan.sync.status.code)
            if index == 0 {
                await team.refuse(waiting)
                #expect(team.errorMessage == nil)
                try await until("Alan is told no") { await invite.check(); return invite.step == .refused }
                #expect(team.waiting.isEmpty)
            } else {
                #expect(await team.letIn(waiting, as: .reader), "\(team.errorMessage ?? "")")
                try await until("Alan let in") { await invite.check(); if case .ready = invite.step { return true } else { return false } }
                #expect(team.members.first { $0.name == "Alan" }?.role == "reader")
            }
        }
    }
}
