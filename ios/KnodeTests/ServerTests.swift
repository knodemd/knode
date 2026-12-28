import Foundation
import KnodeCore
import Testing
@testable import Knode

/// Two people with a real server, by the app from end to end. It runs with the address of one that
/// lets anyone in, as `knode-cloud serve` does on this computer:
/// `TEST_RUNNER_KNODE_SERVER=http://127.0.0.1:4747 xcodebuild test ...`
@MainActor
@Suite(.serialized, .enabled(if: ProcessInfo.processInfo.environment["KNODE_SERVER"] != nil))
struct ServerTests {
    private let server = ProcessInfo.processInfo.environment["KNODE_SERVER"] ?? ""

    private func person(_ name: String, _ test: borrowing TestLibrary) async throws -> AppModel {
        test.library.settings.welcomed = true
        test.library.settings.person = name
        let services = SyncServices(secrets: DeviceKeychain(service: "md.knode.tests.\(UUID().uuidString)"))
        let app = try await AppModel.start(library: test.library, services: services)
        await app.becomeActive()
        return app
    }

    private func isUpToDate(_ app: AppModel, _ id: String) -> Bool { if case .upToDate = app.sync.status(of: id) { true } else { false } }

    /// What the Mac answers, for real, to a phone that had the space, was disconnected and wrote on.
    @Test func whatWasWrittenWhileDisconnectedIsMergedWhenItConnectsAgain() async throws {
        let one = try TestLibrary(), two = try TestLibrary()
        let mac = try await person("Ada", one), phone = try await person("Ada", two)
        let id = mac.space.id
        try await mac.sync.setUpServer(server, name: "Ada")
        try await mac.sync.turnOn(id, through: mac.sync.servers[0])
        let answer = ConnectedPerson(phrase: try #require(mac.sync.phrase), name: "Ada", server: server, spaces: [id])
        try await phone.sync.bringChosen(id, from: try await phone.sync.join(answer))
        phone.reloadSpaces()
        await phone.open(try #require(phone.spaces.first { $0.id == id }))
        let count = phone.spaces.count
        try await phone.sync.remove(phone.sync.servers[0])

        _ = try await phone.store.create(title: "On the phone", body: "alone")
        _ = try await mac.store.create(title: "On the Mac", body: "alone")
        await mac.sync.sync(id)
        try await phone.sync.bringChosen(id, from: try await phone.sync.join(answer))
        await mac.sync.sync(id)
        phone.reloadSpaces()
        #expect(phone.spaces.count == count)
        for app in [mac, phone] {
            try await eventually("both notes") { try await Set(app.store.recent().map(\.node.title)).isSuperset(of: ["On the phone", "On the Mac"]) }
        }
    }

    @Test func twoPeopleShareASpaceFromTheInvitationToTheEnd() async throws {
        let one = try TestLibrary(), two = try TestLibrary(), three = try TestLibrary()
        let ada = try await person("Ada", one), grace = try await person("Grace", two)

        // Ada sets the server up, and her space goes through it.
        #expect(await ada.createSpace(named: "Garden", icon: "🌱"))
        let id = ada.space.id
        let plums = try await ada.store.create(title: "Plums", body: "one\n\ntwo\n\nthree")
        await #expect(throws: SyncProblem.self) { try await ada.sync.setUpServer(server, name: "", typed: newRecoveryPhrase()) }
        #expect(try await ada.sync.setUpServer(server, name: "Ada"))
        ada.sync.phraseKept()
        let hers = ada.sync.servers[0]
        try await ada.sync.turnOn(id, through: hers)
        // The server tells her of her own change too, which may start one more round.
        await eventually("up to date") { isUpToDate(ada, id) && ada.sync.role(in: id) == .owner }

        // Her other device, with the words typed.
        let pad = try await person("Ada", three)
        #expect(try await !pad.sync.setUpServer(server, name: "", typed: ada.sync.phrase))
        #expect(pad.sync.offers.map(\.space.name) == ["Garden"])
        #expect(try await pad.sync.devices(on: pad.sync.servers[0]).count == 2)

        // Grace opens the link, waits, is let in by itself and brings the space.
        let link = try await ada.sync.invite(to: id, as: .editor, days: 7).link
        #expect(try await ada.sync.invites(to: id).count == 1)
        guard case .newServer = try await grace.sync.look(at: link) else { return #expect(Bool(false)) }
        #expect(try await grace.sync.accept(link, name: "Grace"))
        await eventually("she is let in", within: 30) { grace.sync.offers.first { $0.space.id == id }?.space.name == "Garden" }
        try await grace.sync.bring(#require(grace.sync.offers.first))
        grace.reloadSpaces()
        await grace.open(try #require(grace.spaces.first { $0.id == id }))
        #expect(grace.space.icon == "🌱")
        #expect(try await grace.store.recent().map(\.node.title) == ["Plums"])

        // Both write the same note, and it reaches the other by itself.
        let open = NoteModel(route: .note(plums.id), app: grace)
        grace.openNote = open
        await open.load()
        _ = try await ada.store.update(plums.id, body: "one, Ada\n\ntwo\n\nthree")
        open.body = "one\n\ntwo\n\nthree, Grace"
        ada.changed()
        await open.save()
        await eventually("both texts, for both", within: 30) {
            let there = try? await ada.store.node(plums.id).body, here = try? await grace.store.node(plums.id).body
            return there == "one, Ada\n\ntwo\n\nthree, Grace" && here == there
        }
        await open.load()
        let theirs = NoteModel(route: .note(plums.id), app: ada)
        await theirs.load()
        let history = try await theirs.history()
        #expect(Set(history.authors.values.map(\.name)).isSuperset(of: ["Grace"]))

        // A link anyone can read, and its end.
        let shown = try await ada.sync.share(plums.id, title: "Plums", of: id, days: 1)
        #expect(shown.link.contains("#"))
        #expect(try await ada.sync.sharedNotes(on: hers).map(\.title) == ["Plums"])
        try await ada.sync.stopSharing(shown.id, on: hers)
        #expect(try await ada.sync.sharedNotes(on: hers).isEmpty)

        // Reading only, while a note is open.
        let account = try #require(try await ada.sync.people(in: id).first { !$0.you }).account
        #expect(try await ada.sync.people(in: id).first { !$0.you }?.code == grace.sync.myCode)
        try await ada.sync.setRole(.reader, of: account, in: id)
        await eventually("she only reads", within: 30) { !grace.canWrite }
        await #expect(throws: StoreError.readOnly) { _ = try await grace.store.create(title: "No", body: "") }

        // Taken out: her copy stays, and it is hers.
        try await ada.sync.removePerson(account, from: id)
        await eventually("she is out", within: 30) { grace.sync.status(of: id) == .over(deleted: false) }
        #expect(grace.canWrite)
        #expect(try await grace.store.create(title: "Mine now", body: "").title == "Mine now")
        grace.sync.forget(id)

        // Someone whose link proves nothing: a person decides, and says no.
        let broken = try await ada.sync.invite(to: id, as: .editor, days: 1).link
        let cut = broken[..<(try #require(broken.lastIndex(of: ".")))] + "." + String(repeating: "A", count: 43)
        #expect(try await !grace.sync.accept(String(cut), name: "Grace"))
        await eventually("someone waits", within: 30) { ada.sync.reports[id]?.peopleWaiting == 1 }
        #expect(try await ada.sync.people(in: id).first(where: \.waiting)?.account == account)
        try await ada.sync.refuse(account, in: id)
        await eventually("she sees the no", within: 30) { await grace.sync.refresh(grace.sync.servers[0].id); return grace.sync.offers.first?.space.refused == true }

        // Asked again, and let in by hand: her copy joins the space once more, and she leaves.
        let again = try await ada.sync.invite(to: id, as: .editor, days: 1).link
        let half = again[..<(try #require(again.lastIndex(of: ".")))] + "." + String(repeating: "A", count: 43)
        #expect(try await !grace.sync.accept(String(half), name: "Grace"))
        await eventually("she waits again", within: 30) { ada.sync.reports[id]?.peopleWaiting == 1 }
        try await ada.sync.letIn(account, to: id, as: .editor)
        await eventually("she is in", within: 30) { grace.sync.offers.first?.space.name == "Garden" }
        try await grace.sync.bring(#require(grace.sync.offers.first))
        try await eventually("what she wrote alone reaches Ada", within: 30) { try await ada.store.node(titled: "Mine now") != nil }
        try await grace.sync.leaveSpace(id)
        #expect(grace.sync.status(of: id) == .localOnly && grace.spaces.contains { $0.id == id })

        // Out of the server, and out of the account.
        await #expect(throws: SyncProblem.self) { try await ada.sync.deleteFromServer(id, typed: "Gardn") }
        try await ada.sync.deleteFromServer(id, typed: "Garden")
        #expect(ada.sync.status(of: id) == .localOnly)
        #expect(try await ada.store.node(plums.id).title == "Plums")
        try await ada.sync.deleteAccount(on: hers)
        #expect(!ada.sync.isOn && ada.sync.keepsPhrase)
        try await grace.sync.remove(grace.sync.servers[0])
        #expect(!grace.sync.isOn && grace.sync.keepsPhrase && grace.spaces.contains { $0.id == id })
    }
}
