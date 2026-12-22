import Foundation
import Testing
@testable import Knode

/// A store that answers moves from what a test gives it, and keeps what it was asked.
private actor MovingStore: ProjectMovingStore {
    var preview: ProjectMovePreview
    private(set) var undone: [(move: ProjectMove, other: URL)] = []

    init(preview: ProjectMovePreview) { self.preview = preview }

    func previewMove(of project: Node.ID, in space: Space.ID, to destination: URL) async throws -> ProjectMovePreview { preview }
    func moveProject(_ project: Node.ID, in space: Space.ID, to destination: URL) async throws -> ProjectMove {
        ProjectMove(change: 7, space: space, from: preview.from, to: preview.to)
    }
    func lastMove(of project: Node.ID, in space: Space.ID) async throws -> ProjectMove? { nil }
    func undoMove(_ move: ProjectMove, other: URL) async throws { undone.append((move, other)) }
}

@MainActor
struct ProjectMoveTests {
    private static func preview(conflicts: [String] = []) throws -> ProjectMovePreview {
        let object: [String: Any] = [
            "project": ["id": "P", "title": "Site"], "from": ["id": "A", "name": "Personal"], "to": ["id": "B", "name": "Work"],
            "projects": [["id": "P", "title": "Site"]], "notes": 3, "versions": 9, "attachments": 1, "attachment_bytes": 2000,
            "links_kept": 1, "crossing": [["from": "N", "from_title": "Plan", "kind": "related", "to": "M", "to_title": "Diary", "from_moves": true]],
            "folders": [["path": "~/code/site"]], "stays": [["what": "Map", "reason": "canvases stay"]], "conflicts": conflicts,
        ]
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(ProjectMovePreview.self, from: JSONSerialization.data(withJSONObject: object))
    }

    private let work = SpaceItem(url: URL(filePath: "/tmp/Work.knode"), name: "Work", icon: nil, isDefault: false, isMissing: false, isExample: false)

    private func model(_ store: MovingStore) -> ProjectMoveModel {
        ProjectMoveModel(project: project("P", "Site"), space: Space(id: "A", name: "Personal"), url: URL(filePath: "/tmp/Personal.knode"), destinations: [work], store: store)
    }

    private func project(_ id: String, _ title: String, parent: String? = nil) -> ProjectSummary {
        ProjectSummary(id: id, title: title, parent: parent)
    }

    @Test func aProjectIsPreviewedMovedAndBroughtBack() async throws {
        let store = MovingStore(preview: try Self.preview())
        let move = model(store)
        var changes = 0
        move.didChange = { changes += 1 }
        #expect(!move.canMove)
        await move.choose(work)
        #expect(move.canMove)
        let summary = ProjectMoveModel.summary(of: try #require(move.preview))
        #expect(summary.first == "1 project and 3 notes move with their history (9 versions).")
        #expect(summary.last == "Conversations held in ~/code/site are captured into Work from then on.")

        await move.confirm()
        // Moved, the space it went to is settled.
        await move.choose(nil)
        #expect(move.destination?.url == work.url)
        #expect(move.move?.change == 7 && !move.canMove && changes == 1)
        // The change of the space it left, which is open, with the other space beside it.
        #expect(await move.undo())
        let undone = await store.undone
        #expect(undone.count == 1 && undone[0].move.space == "A" && undone[0].other == work.url)
        #expect(changes == 2)
    }

    @Test func aProjectWithConflictsDoesNotMove() async throws {
        let store = MovingStore(preview: try Self.preview(conflicts: ["Work already has Site"]))
        let move = model(store)
        await move.choose(work)
        await move.confirm()
        #expect(!move.canMove && move.move == nil)
    }

    @Test func aProjectCannotGoInsideItself() {
        let projects = [project("A", "Code"), project("B", "Site", parent: "A"), project("C", "Docs", parent: "B"), project("D", "Other")]
        #expect(ParentChoice.isInside("C", "A", projects: projects))
        #expect(!ParentChoice.isInside("A", "C", projects: projects))
        let choice = ParentChoice(node: "B", title: "Site", parent: "A", projects: projects, space: "S", store: PreviewSpaceStore())
        #expect(choice.options.map(\.id) == ["A", "D"])
    }

    @Test func theLastMoveIsReadFromTheHistoryUntilItIsUndone() async throws {
        let service = try FakeKnodeService()
        defer { service.stop() }
        let url = URL(filePath: "/tmp/Test.knode", directoryHint: .isDirectory)
        let store = ServiceSpaceStore(socketURL: service.socketURL, person: "Ada")
        let space = try await store.openSpace(at: url)
        let by: [String: Any] = ["kind": "person", "actor": "Ada"]
        let moved: [String: Any] = [
            "id": 4, "changed_at": 1, "changed_by": by, "action": "project.move", "subject": "P",
            "detail": ["from": ["id": "OTHER", "name": "Personal"], "to": ["id": space.id, "name": "Work"]],
        ]
        service.answer("changes", with: [moved])
        let move = try await store.lastMove(of: "P", in: space.id)
        #expect(move?.change == 4 && move?.from.name == "Personal")
        service.answer("changes", with: [["id": 5, "changed_at": 2, "changed_by": by, "action": "undo", "subject": "P", "undoes": 4], moved])
        #expect(try await store.lastMove(of: "P", in: space.id) == nil)
    }
}
