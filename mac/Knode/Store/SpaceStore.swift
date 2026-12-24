import Foundation

/// Everything the app needs from a space.
///
/// `ServiceSpaceStore` implements it through Knode Service, `CoreSpaceStore` with the Rust core
/// (`core/crates/knode-ffi`) in the app, `RoutingSpaceStore` with whichever of the two is available,
/// and `PreviewSpaceStore` with example notes in memory. Every method is async so a store never blocks
/// the main thread.
public protocol SpaceStore: Sendable {
    /// Who the store writes as: the name of the person in the provenance of every change.
    var person: String { get }

    /// Creates a new, empty `.knode` package at `url` and opens it.
    func createSpace(at url: URL, name: String) async throws -> Space

    /// Opens the `.knode` package at `url`.
    func openSpace(at url: URL) async throws -> Space

    /// Every node in the space, newest first (by last update).
    func listNodes(in space: Space.ID) async throws -> [NodeSummary]

    /// The most nodes `listNodes` answers with for the space, or nil when it lists them all.
    func listLimit(in space: Space.ID) async -> Int?

    /// The projects of a space, by title: nodes of kind `project`, with their parent and counts.
    func projects(in space: Space.ID) async throws -> [ProjectSummary]

    /// The notes that are part of a project, most recently changed first.
    func projectNotes(_ project: Node.ID, in space: Space.ID) async throws -> [NodeSummary]

    /// One node with its whole Markdown body.
    func node(_ id: Node.ID, in space: Space.ID) async throws -> Node

    /// Creates a node and returns it.
    func createNode(in space: Space.ID, title: String, body: String) async throws -> Node

    /// Changes the title, the body or both; `nil` leaves a field as it is. With `base`, the body
    /// the new one was written over, what others wrote to the note since then stays.
    func updateNode(_ id: Node.ID, in space: Space.ID, title: String?, body: String?, over base: String?) async throws -> Node

    /// Full-text search over titles and bodies, best match first.
    func search(_ query: String, in space: Space.ID) async throws -> [NodeSummary]

    /// Searches by words, by meaning or both (`mode`), best match first. When meaning cannot be
    /// used, the search runs by words and the results say why.
    func search(_ query: String, mode: SearchMode, in space: Space.ID) async throws -> SearchResults

    /// Renames the space: its name in `manifest.json`. The package keeps its file name.
    func renameSpace(_ space: Space.ID, to name: String) async throws -> Space

    /// The icon of the space (`space.icon`), or `nil` when it has none.
    func icon(of space: Space.ID) async throws -> String?

    /// Sets the icon of the space, one emoji, or removes it with `nil`.
    func setIcon(_ icon: String?, of space: Space.ID) async throws

    /// The space as it is now: its name and icon, which someone else may have changed.
    func spaceDetails(_ space: Space.ID) async throws -> Space

    /// Whether captured agent conversations are written to the space (`capture.enabled`).
    func captureEnabled(in space: Space.ID) async throws -> Bool

    /// Whether the space takes no captured conversations yet, because it is new and nobody has set
    /// it up, although capture is not off.
    func captureWaits(in space: Space.ID) async throws -> Bool

    /// Turns capture into the space on or off. Off, nothing captured is written to it.
    func setCaptureEnabled(_ enabled: Bool, in space: Space.ID) async throws

    /// The folders that feed the space, oldest first.
    func folders(of space: Space.ID) async throws -> [SpaceFolder]

    /// Adds a folder to the space, or changes one, and returns it.
    func setFolder(_ folder: FolderDraft, in space: Space.ID) async throws -> SpaceFolder

    /// Removes a folder from the space. Nothing captured from it is removed.
    func removeFolder(_ folder: SpaceFolder.ID, from space: Space.ID) async throws

    /// The project folders of these spaces that overlap, each pair once (`folders.overlaps`).
    func folderOverlaps(spaces: [URL]) async throws -> [FolderOverlap]

    /// Stops using the space. Nothing on disk changes.
    func closeSpace(_ space: Space.ID) async

    /// Every version of a node, newest first, with who changed it and when.
    func history(of node: Node.ID, in space: Space.ID) async throws -> [NoteVersion]

    /// Puts a node back to one of its versions (`NoteVersion.seq`) and returns it.
    func restore(_ node: Node.ID, to version: Int64, in space: Space.ID) async throws -> Node

    /// The changes made to a node, newest first, at most `limit`: its edits, restores and the undos
    /// of them, with who made each.
    func changes(of node: Node.ID, in space: Space.ID, limit: Int) async throws -> [ChangeRecord]

    /// Undoes a change (`NoteVersion.changeID`). Fails with `SpaceStoreError.undoConflict` when
    /// later changes touched the same notes, unless `force` is set: ask the person first.
    func undo(change: Int64, in space: Space.ID, force: Bool) async throws

    /// Changes made to open spaces by someone else, such as an agent writing through Knode
    /// Service, as they happen. A store that sees no one else's changes returns a stream that ends
    /// at once.
    func changes() -> AsyncStream<SpaceChange>
}

extension SpaceStore {
    public func changes() -> AsyncStream<SpaceChange> {
        AsyncStream { $0.finish() }
    }

    /// ``updateNode(_:in:title:body:over:)`` with a body that replaces whatever is there.
    public func updateNode(_ id: Node.ID, in space: Space.ID, title: String?, body: String?) async throws -> Node {
        try await updateNode(id, in: space, title: title, body: body, over: nil)
    }

    /// A store lists every node unless it says otherwise.
    public func listLimit(in space: Space.ID) async -> Int? {
        nil
    }

    /// The projects of a space, by title. A store without projects has none.
    public func projects(in space: Space.ID) async throws -> [ProjectSummary] { [] }

    /// The notes that are part of a project, most recently changed first.
    public func projectNotes(_ project: Node.ID, in space: Space.ID) async throws -> [NodeSummary] { [] }

    /// Only Knode Service compares the folders of several spaces; other stores find none.
    public func folderOverlaps(spaces: [URL]) async throws -> [FolderOverlap] { [] }
}

/// A change to a space, made by the app or by anyone else.
public struct SpaceChange: Sendable, Hashable {
    public enum Kind: String, Sendable {
        case create, update, delete, link, unlink
        /// Changes may have been missed: reload everything shown from the space.
        case reload
        /// The space was renamed.
        case renamed
        /// A setting of the space changed, such as its icon or capture.
        case settings
        /// A folder of the space was added, changed or removed.
        case folders
        /// A kind of link was defined, changed or removed.
        case linkKinds
        /// A graph view or a canvas was created, changed or removed, or nodes or groups were
        /// placed on it.
        case views
        /// An agent read `nodes`: nothing changed, the person can watch what it looks at.
        case activity
    }

    public var space: Space.ID
    /// The node that changed; `nil` for `reload` and the changes to the space itself.
    public var nodeID: Node.ID?
    public var kind: Kind
    /// For a body written through its document by Knode Service: the version of the document
    /// now. An open editor that has another version catches up.
    public var version: String?
    /// Who made the change, when the store knows.
    public var author: Author?
    /// For `activity`: the nodes the agent read.
    public var nodes: [Node.ID] = []

    public init(space: Space.ID, nodeID: Node.ID?, kind: Kind, version: String? = nil, author: Author? = nil, nodes: [Node.ID] = []) {
        self.space = space
        self.nodeID = nodeID
        self.kind = kind
        self.version = version
        self.author = author
        self.nodes = nodes
    }
}

/// A store of spaces other people may have too.
public protocol SharedSpaceStore: Sendable {
    /// Whether capture into the space waits for this person's yes on this Mac.
    func captureAsks(in space: Space.ID) async throws -> Bool
}
