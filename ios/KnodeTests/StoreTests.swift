import Foundation
import KnodeCore
import Testing
@testable import Knode

/// A library in a folder of its own, removed when the test ends.
struct TestLibrary: ~Copyable {
    let library: SpaceLibrary
    private let root: URL
    private let suite = "knode-tests-\(UUID().uuidString)"

    init() throws {
        root = FileManager.default.temporaryDirectory.appending(path: "KnodeTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        library = try SpaceLibrary(folder: root.appending(path: "Spaces"), settings: SharedSettings(suite: suite))
        library.settings.person = "Ada"
    }

    func store() async throws -> SpaceStore { library.store(for: try await library.create(named: "Test")) }

    func file(_ name: String, _ data: Data) throws -> URL {
        let url = root.appending(path: name)
        try data.write(to: url)
        return url
    }

    deinit {
        try? FileManager.default.removeItem(at: root)
        UserDefaults().removePersistentDomain(forName: suite)
    }
}

struct StoreTests {
    @Test func createsSearchesEditsDeletesAndUndoes() async throws {
        let test = try TestLibrary()
        let store = try await test.store()
        let note = try await store.create(title: "Café in Lisbon", body: "Pastéis with **Grace**")
        #expect(note.updatedBy.actor == "Ada")
        // Accents and case do not matter, and the last word may be half typed.
        #expect(try await store.search("cafe lisb").map(\.node.id) == [note.id])
        #expect(try await store.search("PASTEIS").first?.snippet.contains("Past") == true)

        try await store.update(note.id, title: "Café in Porto")
        #expect(try await store.search("lisbon").isEmpty)
        let change = try #require(try await store.delete(note.id))
        await #expect(throws: StoreError.notFound) { try await store.node(note.id) }
        #expect(try await store.deleted().map(\.title) == ["Café in Porto"])
        try await store.undo(change)
        #expect(try await store.node(note.id).title == "Café in Porto")
        #expect(try await store.deleted().isEmpty)
    }

    @Test func keepsEveryVersionAndRestoresOne() async throws {
        let test = try TestLibrary()
        let store = try await test.store()
        let note = try await store.create(title: "Plan", body: "one")
        try await store.update(note.id, body: "two")
        let history = try await store.history(of: note.id)
        #expect(history.map(\.body) == ["two", "one"])
        #expect(try await store.restore(note.id, to: history[1].seq).body == "one")
    }

    @Test func linksBothWaysTagsAndProjects() async throws {
        let test = try TestLibrary()
        let store = try await test.store()
        let project = try await store.createProject(named: "Engine")
        let a = try await store.create(title: "A", body: "See [[B]]")
        let b = try await store.create(title: "B", body: "")
        try await store.addToProject(b.id, project: project.id)
        #expect(try await store.links(of: b.id).contains { !$0.outgoing && $0.node == a.id })
        #expect(try await store.notes(ofProject: project.id).map(\.id) == [b.id])
        #expect(try await store.node(titled: "b") == b.id)
        _ = try await store.setTags(["#Trip"], of: a.id)
        #expect(try await store.tags().map(\.tag) == ["trip"])
        #expect(try await store.notes(tagged: "trip").map(\.id) == [a.id])
    }

    @Test func opensAgainAfterBeingReleased() async throws {
        let test = try TestLibrary()
        let store = try await test.store()
        let note = try await store.create(title: "Kept", body: "")
        await store.release()
        #expect(try await store.node(note.id).title == "Kept")
    }

    /// The share extension and the app are two processes on the same files.
    @Test func twoStoresOnOneSpaceSeeEachOther() async throws {
        let test = try TestLibrary()
        let app = try await test.store()
        let share = SpaceStore(url: app.url, person: "Ada")
        _ = try await app.recent()
        let saved = try await share.create(title: "From another app", body: "", source: "https://example.com")
        #expect(try await app.recent().first?.id == saved.id)
        #expect(try await app.node(saved.id).createdBy.source == "https://example.com")
    }

    @Test func attachmentsOpenUnderTheirName() async throws {
        let test = try TestLibrary()
        let store = try await test.store()
        let note = try await store.create(title: "Papers", body: "")
        let attached = try await store.attach(try test.file("notes.pdf", Data("%PDF-1.4".utf8)), to: note.id)
        let file = try #require(try await store.file(of: attached))
        #expect(file.lastPathComponent == "notes.pdf")
        #expect(try Data(contentsOf: file) == Data("%PDF-1.4".utf8))
    }
}

struct LibraryTests {
    @Test func listsCreatesAndRemovesSpaces() async throws {
        let test = try TestLibrary()
        #expect(test.library.defaultSpace() == nil)
        let work = try await test.library.create(named: "Work/Life")
        let again = try await test.library.create(named: "Work/Life")
        #expect(work.url != again.url)
        #expect(test.library.spaces().map(\.name) == ["Work/Life", "Work/Life"])
        test.library.settings.currentSpace = again.id
        #expect(test.library.defaultSpace()?.id == again.id)
        try test.library.remove(again)
        #expect(test.library.defaultSpace()?.id == work.id)
    }
}
