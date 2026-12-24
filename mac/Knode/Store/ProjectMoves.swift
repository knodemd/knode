import Foundation

/// A space a project moves from or to.
public struct ProjectMoveSpace: Codable, Hashable, Sendable {
    public var id: Space.ID
    public var name: String
}

/// What moving a project to another space would do, worked out by the core without writing.
public struct ProjectMovePreview: Decodable, Hashable, Sendable {
    public struct Item: Decodable, Hashable, Sendable {
        public var id: Node.ID
        public var title: String
    }

    /// A link between a note that moves and one that stays, which does not cross spaces.
    public struct Crossing: Decodable, Hashable, Sendable {
        public var from: Node.ID
        public var fromTitle: String
        public var kind: String
        public var to: Node.ID
        public var toTitle: String
    }

    public struct Folder: Decodable, Hashable, Sendable {
        public var path: String
    }

    /// Something that stays in the space it is in, and why.
    public struct Staying: Decodable, Hashable, Sendable {
        public var what: String
        var reason: String
        var notice: CoreNotice?

        /// Why it stays, in the app's language.
        var reasonText: String { notice?.text ?? reason }
    }

    public var project: Item
    public var from: ProjectMoveSpace
    public var to: ProjectMoveSpace
    /// The project and every project inside it.
    public var projects: [Item]
    public var notes: Int
    public var versions: Int
    public var attachments: Int
    public var attachmentBytes: Int64
    public var linksKept: Int
    public var crossing: [Crossing]
    public var folders: [Folder]
    public var stays: [Staying]
    /// Why it cannot move now; empty when it can.
    public var conflicts: [String]
    var conflictNotices: [CoreNotice]?

    /// The conflicts in the app's language.
    var conflictTexts: [String] { conflictNotices.map { $0.map(\.text) } ?? conflicts }
}

/// A project that moved. The move is one change in each of the two spaces; undoing takes either.
public struct ProjectMove: Hashable, Sendable {
    /// The `project.move` change in `space`.
    public var change: Int64
    /// The space, of the two, that the change is in.
    public var space: Space.ID
    public var from: ProjectMoveSpace
    public var to: ProjectMoveSpace
}

/// Moves projects between spaces. Only Knode Service does it for the app, as it holds both spaces.
protocol ProjectMovingStore: Sendable {
    func previewMove(of project: Node.ID, in space: Space.ID, to destination: URL) async throws -> ProjectMovePreview
    func moveProject(_ project: Node.ID, in space: Space.ID, to destination: URL) async throws -> ProjectMove
    /// The last move that brought the project to `space`, unless it was undone.
    func lastMove(of project: Node.ID, in space: Space.ID) async throws -> ProjectMove?
    /// Undoes a move in both spaces; `other` is where the one that is not `move.space` is.
    func undoMove(_ move: ProjectMove, other: URL) async throws
}

extension ServiceSpaceStore: ProjectMovingStore {
    private struct Moved: Decodable, Sendable {
        var preview: ProjectMovePreview
        var fromChange: Int64
    }

    private struct MoveChange: Decodable, Sendable {
        struct Detail: Decodable, Sendable {
            var from: ProjectMoveSpace?
            var to: ProjectMoveSpace?
        }

        var id: Int64
        var action: String
        var undoes: Int64?
        var detail: Detail?
    }

    private struct Undone: Decodable, Sendable {
        var project: Node.ID
    }

    private func moveParams(_ project: Node.ID, _ space: Space.ID, _ destination: URL, dryRun: Bool) throws -> [String: JSONValue] {
        ["space": .string(try path(space)), "to": .string(Self.path(of: destination)), "project": .string(project), "dry_run": .bool(dryRun), "by": author]
    }

    func previewMove(of project: Node.ID, in space: Space.ID, to destination: URL) async throws -> ProjectMovePreview {
        try await call("project.move", moveParams(project, space, destination, dryRun: true), as: ProjectMovePreview.self, node: project)
    }

    func moveProject(_ project: Node.ID, in space: Space.ID, to destination: URL) async throws -> ProjectMove {
        let moved = try await call("project.move", moveParams(project, space, destination, dryRun: false), as: Moved.self, node: project)
        return ProjectMove(change: moved.fromChange, space: space, from: moved.preview.from, to: moved.preview.to)
    }

    func lastMove(of project: Node.ID, in space: Space.ID) async throws -> ProjectMove? {
        let params: [String: JSONValue] = ["space": .string(try path(space)), "subject": .string(project), "limit": .int(1000)]
        let changes = try await call("changes", params, as: [MoveChange].self, node: project)
        let undone = Set(changes.compactMap(\.undoes))
        guard let last = changes.first(where: { $0.action == "project.move" }), !undone.contains(last.id),
              let from = last.detail?.from, let to = last.detail?.to, to.id == space
        else { return nil }
        return ProjectMove(change: last.id, space: space, from: from, to: to)
    }

    func undoMove(_ move: ProjectMove, other: URL) async throws {
        let params: [String: JSONValue] = ["space": .string(try path(move.space)), "change": .int(move.change), "other": .string(Self.path(of: other)), "by": author]
        _ = try await call("project.move.undo", params, as: Undone.self, change: move.change)
    }
}

extension RoutingSpaceStore: ProjectMovingStore {
    /// Runs on Knode Service: a move needs both spaces, and the app alone holds one at a time.
    private func moving<T: Sendable>(_ space: Space.ID, _ work: (any ProjectMovingStore) async throws -> T) async throws -> T {
        try await route(space, retry: false) { store in
            guard let store = store as? any ProjectMovingStore else {
                throw SpaceStoreError.invalid(String(localized: "moving a project needs Knode Service, which is not running. Start it from the Knode menu"))
            }
            return try await work(store)
        }
    }

    func previewMove(of project: Node.ID, in space: Space.ID, to destination: URL) async throws -> ProjectMovePreview {
        try await moving(space) { try await $0.previewMove(of: project, in: space, to: destination) }
    }

    func moveProject(_ project: Node.ID, in space: Space.ID, to destination: URL) async throws -> ProjectMove {
        try await moving(space) { try await $0.moveProject(project, in: space, to: destination) }
    }

    func lastMove(of project: Node.ID, in space: Space.ID) async throws -> ProjectMove? {
        try await moving(space) { try await $0.lastMove(of: project, in: space) }
    }

    func undoMove(_ move: ProjectMove, other: URL) async throws {
        try await moving(move.space) { try await $0.undoMove(move, other: other) }
    }
}
