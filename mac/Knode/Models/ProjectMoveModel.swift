import Foundation
import Observation

/// Moving a project to another space: choosing the space, seeing what would happen, moving it,
/// and taking it back.
@MainActor
@Observable
final class ProjectMoveModel {
    let project: Node.ID
    let title: String
    let spaceID: Space.ID
    let spaceURL: URL
    let spaceName: String
    /// The other spaces it can go to.
    let destinations: [SpaceItem]
    /// Whether the space it leaves syncs, so that it leaves other devices and people too.
    let syncs: Bool

    private(set) var destination: SpaceItem?
    private(set) var preview: ProjectMovePreview?
    /// The move, once it is made.
    private(set) var move: ProjectMove?
    /// The space it went to, whatever is chosen since.
    @ObservationIgnored private var movedTo: URL?
    private(set) var isBusy = false
    private(set) var errorMessage: String?
    /// Runs after the project left the space, or came back to it.
    @ObservationIgnored var didChange: (@MainActor () async -> Void)?

    @ObservationIgnored private let store: any ProjectMovingStore

    init(project: ProjectSummary, space: Space, url: URL, destinations: [SpaceItem], syncs: Bool = false, store: any ProjectMovingStore) {
        self.project = project.id
        title = project.title
        spaceID = space.id
        spaceURL = url
        spaceName = space.name
        self.destinations = destinations
        self.syncs = syncs
        self.store = store
    }

    var canMove: Bool { !isBusy && move == nil && preview?.conflicts.isEmpty == true }

    /// Chooses the space to move to and works out what would happen.
    func choose(_ destination: SpaceItem?) async {
        guard !isBusy, move == nil else { return }
        self.destination = destination
        preview = nil
        errorMessage = nil
        guard let destination else { return }
        do {
            let found = try await store.previewMove(of: project, in: spaceID, to: destination.url)
            // Another space may have been chosen meanwhile.
            if self.destination == destination { preview = found }
        } catch {
            if self.destination == destination { errorMessage = error.localizedDescription }
        }
    }

    func confirm() async {
        guard canMove, let destination else { return }
        await run {
            self.move = try await self.store.moveProject(self.project, in: self.spaceID, to: destination.url)
            self.movedTo = destination.url
        }
    }

    /// Puts the project back in the space it left. Returns whether it is back.
    func undo() async -> Bool {
        guard let move, let movedTo, !isBusy else { return false }
        await run {
            try await self.store.undoMove(move, other: movedTo)
            self.move = nil
        }
        return self.move == nil
    }

    private func run(_ work: () async throws -> Void) async {
        isBusy = true
        errorMessage = nil
        defer { isBusy = false }
        do {
            try await work()
            await didChange?()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    /// What moves, in sentences.
    static func summary(of preview: ProjectMovePreview) -> [String] {
        let projects = String(localized: "\(preview.projects.count) projects")
        let notes = String(localized: "\(preview.notes) notes")
        let versions = String(localized: "\(preview.versions) versions")
        var lines = [String(localized: "\(projects) and \(notes) move with their history (\(versions)).")]
        if preview.attachments > 0 {
            let size = ByteCountFormatter.string(fromByteCount: preview.attachmentBytes, countStyle: .file)
            lines.append(String(localized: "\(preview.attachments) attached files go with them (\(size))."))
        }
        if preview.linksKept > 0 {
            lines.append(String(localized: "\(preview.linksKept) links among them are kept."))
        }
        for folder in preview.folders {
            lines.append(String(localized: "Conversations held in \(folder.path) are captured into \(preview.to.name) from then on."))
        }
        return lines
    }
}

/// Which project a project or a note is part of, and changing it.
@MainActor
@Observable
final class ParentChoice: Identifiable {
    let node: Node.ID
    let title: String
    /// The projects it can be part of: never itself, nor one inside it.
    let options: [ProjectSummary]
    /// The project chosen, or nil for none.
    var parent: Node.ID?
    private(set) var isBusy = false
    private(set) var errorMessage: String?
    @ObservationIgnored var didChange: (@MainActor () async -> Void)?

    @ObservationIgnored private let spaceID: Space.ID
    @ObservationIgnored private let projects: Set<Node.ID>
    @ObservationIgnored private let store: any MapStore
    static let partOf = "part-of"

    init(node: Node.ID, title: String, parent: Node.ID?, projects: [ProjectSummary], space: Space.ID, store: any MapStore) {
        self.node = node
        self.title = title
        self.parent = parent
        options = projects.filter { !Self.isInside($0.id, node, projects: projects) }
        self.projects = Set(projects.map(\.id))
        spaceID = space
        self.store = store
    }

    /// Whether `project` is `other` or inside it, at any depth.
    static func isInside(_ project: Node.ID, _ other: Node.ID, projects: [ProjectSummary]) -> Bool {
        var seen: Set<Node.ID> = []
        var at: Node.ID? = project
        while let id = at, seen.insert(id).inserted {
            if id == other { return true }
            at = projects.first { $0.id == id }?.parent
        }
        return false
    }

    /// Makes the node part of the chosen project and of no other. Returns whether it did.
    func apply() async -> Bool {
        guard !isBusy else { return false }
        isBusy = true
        errorMessage = nil
        defer { isBusy = false }
        do {
            let links = try await store.links(of: node, in: spaceID)
            let current = links.filter { $0.outgoing && $0.kind == Self.partOf && projects.contains($0.to) }.map(\.to)
            // The new link first: a failure half way leaves the node in a project, never in none.
            if let parent, !current.contains(parent) {
                try await store.link(from: node, to: parent, kind: Self.partOf, in: spaceID)
            }
            for old in current where old != parent {
                try await store.unlink(from: node, to: old, kind: Self.partOf, in: spaceID)
            }
            await didChange?()
            return true
        } catch {
            errorMessage = error.localizedDescription
            return false
        }
    }
}
