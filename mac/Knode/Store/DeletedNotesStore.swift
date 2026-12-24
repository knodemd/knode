import Foundation

/// The notes whose file was deleted from the live Markdown folder of a space.
///
/// Knode never deletes a note because its file is gone: Knode Service marks it with the property
/// `markdown.deleted`, stops writing it to the folder, and waits for the person to decide.
/// `ServiceSpaceStore` implements it through Knode Service, `CoreSpaceStore` with the core in the
/// app, and `RoutingSpaceStore` with whichever of the two holds the space.
public protocol DeletedNotesStore: Sendable {
    /// The notes waiting for the person, newest first.
    func deletedNotes(in space: Space.ID) async throws -> [DeletedNote]

    /// Keeps a note: its mark is removed, and its file is written to the folder again.
    func keepDeletedNote(_ id: Node.ID, in space: Space.ID) async throws

    /// Deletes a note as the person. Its history keeps it, so the delete can be undone.
    func deleteNode(_ id: Node.ID, in space: Space.ID) async throws

    /// Recently Deleted: the notes that were deleted and can be brought back, the last one first.
    func recentlyDeleted(in space: Space.ID) async throws -> [RecentlyDeletedNote]

    /// Erases a note and every version of it for good, as the person: only if it is still
    /// deleted at this version, the one the list gave.
    func eraseNode(_ id: Node.ID, version: Int64, in space: Space.ID) async throws
}

/// A note in Recently Deleted.
public struct RecentlyDeletedNote: Identifiable, Hashable, Sendable {
    public var id: Node.ID
    public var title: String
    public var deletedAt: Date
    /// Its last version, which `SpaceStore.restore` takes to bring it back.
    public var version: Int64
    /// When it goes by itself: only for the copy of a note erased for good on another device. Any
    /// other stays until the person erases it.
    public var until: Date?
    /// Whether the person may erase it for good.
    public var mayErase: Bool

    public init(id: Node.ID, title: String, deletedAt: Date, version: Int64, until: Date? = nil, mayErase: Bool = true) {
        self.id = id
        self.title = title
        self.deletedAt = deletedAt
        self.version = version
        self.until = until
        self.mayErase = mayErase
    }
}

/// A note whose file was deleted from the live Markdown folder.
public struct DeletedNote: Identifiable, Hashable, Sendable {
    public var id: Node.ID
    public var title: String
    /// The path the file had in the folder.
    public var path: String

    public init(id: Node.ID, title: String, path: String) {
        self.id = id
        self.title = title
        self.path = path
    }
}
