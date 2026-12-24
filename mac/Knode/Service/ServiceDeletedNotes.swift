import Foundation

extension ServiceSpaceStore: DeletedNotesStore {
    public func deletedNotes(in space: Space.ID) async throws -> [DeletedNote] {
        let path = try path(space)
        return try await call("markdown.deleted.list", ["space": .string(path)], as: [WireDeletedNote].self)
            .map { DeletedNote(id: $0.id, title: $0.title, path: $0.path) }
    }

    public func keepDeletedNote(_ id: Node.ID, in space: Space.ID) async throws {
        let path = try path(space)
        _ = try await call("markdown.deleted.keep", ["space": .string(path), "id": .string(id)], as: Bool.self, node: id)
    }

    public func deleteNode(_ id: Node.ID, in space: Space.ID) async throws {
        let path = try path(space)
        let params: [String: JSONValue] = ["space": .string(path), "id": .string(id), "by": author]
        _ = try await call("node.delete", params, as: WireNothing?.self, node: id)
    }

    public func recentlyDeleted(in space: Space.ID) async throws -> [RecentlyDeletedNote] {
        let path = try path(space)
        return try await call("deleted.list", ["space": .string(path), "limit": .int(500)], as: [WireRecentlyDeleted].self).map(\.note)
    }

    public func eraseNode(_ id: Node.ID, version: Int64, in space: Space.ID) async throws {
        let path = try path(space)
        let params: [String: JSONValue] = ["space": .string(path), "id": .string(id), "version": .int(version), "by": author]
        _ = try await call("purge", params, as: WireChange.self, node: id)
    }
}

struct WireRecentlyDeleted: Decodable, Sendable {
    var id: String
    var title: String
    var deletedAt: Int64
    var version: Int64
    var until: Int64?
    var mayErase: Bool

    var note: RecentlyDeletedNote {
        func date(_ milliseconds: Int64) -> Date { Date(timeIntervalSince1970: Double(milliseconds) / 1000) }
        return RecentlyDeletedNote(id: id, title: title, deletedAt: date(deletedAt), version: version, until: until.map(date), mayErase: mayErase)
    }
}

struct WireDeletedNote: Decodable, Sendable {
    var id: String
    var title: String
    var path: String
}
