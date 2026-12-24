import Foundation
import KnodeCore
import Observation

/// Text of a person that is not in its space yet, with all it takes to write it later.
struct UnsavedNote: Codable, Identifiable, Equatable {
    /// The visit to the note it comes from.
    var id: UUID
    var space: String
    /// The note it changes, or nil for one still to be made.
    var node: Node.ID?
    var title: String
    var body: String
    /// What the note said when this was started.
    var baseTitle: String
    var baseBody: String
    /// Where a new note goes.
    var section: ListSection
}

/// Keeps what is written until its space has it. It goes to a file of its own before every save, so
/// neither a full space, a busy one nor an app that iOS ends in the middle loses a word.
@MainActor
@Observable
final class UnsavedNotes {
    private let folder: URL
    private(set) var notes: [UUID: UnsavedNote] = [:]
    /// Those a save already failed for: the app says so until they are in.
    private(set) var failed: Set<UUID> = []
    /// The notes made from drafts, so a draft saved again never makes a second one.
    @ObservationIgnored private(set) var made: [UUID: Node.ID] = [:]

    init(folder: URL) {
        self.folder = folder
        let files = (try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)) ?? []
        for file in files where file.pathExtension == "json" {
            guard let data = try? Data(contentsOf: file), let note = try? JSONDecoder().decode(UnsavedNote.self, from: data) else { continue }
            notes[note.id] = note
            failed.insert(note.id)
        }
    }

    func note(changing node: Node.ID, in space: String) -> UnsavedNote? {
        notes.values.first { $0.space == space && ($0.node ?? made[$0.id]) == node }
    }

    func keep(_ note: UnsavedNote) {
        guard notes[note.id] != note else { return }
        notes[note.id] = note
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        // On a full disk this fails too, and the text stays in memory for the next try.
        try? JSONEncoder().encode(note).write(to: file(note.id), options: .atomic)
    }

    func fail(_ id: UUID) { failed.insert(id) }

    /// The space has it, as `node`.
    func saved(_ id: UUID, as node: Node.ID) {
        made[id] = node
        drop(id)
    }

    func drop(_ id: UUID) {
        notes[id] = nil
        failed.remove(id)
        try? FileManager.default.removeItem(at: file(id))
    }

    /// The person deleted the space, and everything in it.
    func drop(space: String) { for note in notes.values where note.space == space { drop(note.id) } }

    private func file(_ id: UUID) -> URL { folder.appending(path: "\(id.uuidString).json") }
}

extension SpaceStore {
    /// Writes kept text into the space: over its note, or as a new one when there is none or it was
    /// deleted meanwhile.
    /// - Parameters:
    ///   - known: the note a draft became already, if it did.
    ///   - again: a save of it was tried before, and may have got as far as making the note.
    func write(_ note: UnsavedNote, known: Node.ID?, again: Bool) async throws -> (node: Node, isNew: Bool) {
        if let id = note.node ?? known {
            do {
                let node = try await update(id, title: note.title == note.baseTitle ? nil : note.title, body: note.body, over: note.baseBody)
                return (node, false)
            } catch StoreError.notFound {}
        }
        let title = note.title.trimmingCharacters(in: .whitespacesAndNewlines)
        if again, let id = try await node(titled: Self.linkable(title)), let same = try? await node(id), same.body == note.body { return (same, true) }
        var made = try await create(title: title.isEmpty ? Saver.untitled : title, body: note.body)
        // The text is in: that it could not be filed is no reason to write it twice.
        switch note.section {
        case .project(let id, _): try? await addToProject(made.id, project: id)
        case .tag(let tag): made = (try? await setTags([tag], of: made.id)) ?? made
        default: break
        }
        return (made, true)
    }
}
