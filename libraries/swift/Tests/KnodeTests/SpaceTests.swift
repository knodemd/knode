import Foundation
import Testing

@testable import Knode

struct SpaceTests {
    let ada = Author(name: "Ada")

    func path(_ name: String) throws -> String {
        let folder = FileManager.default.temporaryDirectory
            .appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder.appendingPathComponent(name).path
    }

    @Test func writesAndReadsASpace() throws {
        let path = try path("Garden.knode")
        var space = try Space.create(path: path, name: "Garden")
        let beds = try space.createNode(
            node: NewNode(title: "Beds", body: "Tomato", properties: ["mood": "good"]), by: ada)
        let plan = try space.createNode(
            node: NewNode(title: "Plan", body: "See [[Beds]]."), by: Author(name: "bot", agent: true))
        #expect(try space.links(id: beds.id).map(\.id) == [plan.id])
        _ = try space.updateNode(id: beds.id, changes: NodeChanges(title: "Raised beds"), by: ada)
        #expect(try space.node(id: plan.id)?.body == "See [[Raised beds]].")

        space = try Space.open(path: path)
        #expect(space.name() == "Garden")
        #expect(try space.count() == 2)
        #expect(try space.search(query: "tom", limit: 5).map(\.id) == [beds.id])
        #expect(try space.node(id: beds.id)?.properties == ["mood": "good"])
    }

    @Test func namesItsErrors() throws {
        #expect(throws: KnodeError.self) { try Space.open(path: "/nowhere/No.knode") }
        let space = try Space.create(path: path("Errors.knode"), name: "Errors")
        #expect(throws: KnodeError.self) {
            try space.createNode(node: NewNode(title: " "), by: ada)
        }
    }

    @Test func readsMarkdown() {
        #expect(plainText(markdown: "# Plan\n\nShip **it**.") == "Plan\nShip it.")
        #expect(wikiLinks(markdown: "[[Beds|the beds]]").first?.label == "the beds")
    }
}
