import Foundation
import Observation

/// The notes of a space that were deleted and can be brought back, and what the person does with
/// each: read it, bring it back or erase it for good.
@MainActor
@Observable
final class RecentlyDeletedModel {
    let spaceID: Space.ID

    /// The last deleted first.
    private(set) var notes: [RecentlyDeletedNote] = []
    /// The note whose text is shown, and its text.
    private(set) var reading: Node.ID?
    private(set) var text = ""
    private(set) var isWorking = false
    var errorMessage: String?
    /// Called after a note came back or went, so the list of notes follows.
    @ObservationIgnored var onChange: (@MainActor () async -> Void)?

    @ObservationIgnored private let store: any DeletedNotesStore & SpaceStore

    init(spaceID: Space.ID, store: any DeletedNotesStore & SpaceStore, notes: [RecentlyDeletedNote] = []) {
        self.spaceID = spaceID
        self.notes = notes
        self.store = store
    }

    func load() async {
        do {
            notes = try await store.recentlyDeleted(in: spaceID)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    /// Shows the text a note had when it was deleted, or hides it.
    func read(_ note: RecentlyDeletedNote) async {
        guard reading != note.id else { reading = nil; return }
        do {
            let versions = try await store.history(of: note.id, in: spaceID)
            text = versions.first { $0.seq == note.version }?.body ?? ""
            reading = note.id
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    /// Brings a note back as it was, with its links.
    func bringBack(_ note: RecentlyDeletedNote) async {
        await work { _ = try await self.store.restore(note.id, to: note.version, in: self.spaceID) }
    }

    /// Erases a note and every version of it for good. Ask first: nothing brings it back.
    func erase(_ note: RecentlyDeletedNote) async {
        await work { try await self.store.eraseNode(note.id, version: note.version, in: self.spaceID) }
    }

    private func work(_ body: () async throws -> Void) async {
        isWorking = true
        defer { isWorking = false }
        do {
            try await body()
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
        let failure = errorMessage
        await load()
        errorMessage = failure ?? errorMessage
        await onChange?()
    }
}
