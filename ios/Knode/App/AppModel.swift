import KnodeCore
import Observation
import SwiftUI

/// What the middle column lists.
enum ListSection: Hashable, Codable {
    case recent
    case all
    case project(id: String, title: String)
    case tag(String)
    case deleted
}

/// What the reading column shows.
enum NoteRoute: Hashable {
    case note(Node.ID)
    /// A note being started: it is written to the space once it has a title or text.
    case draft(UUID, title: String, section: ListSection)
}

/// A message at the bottom of the screen, with the way to take back what it says.
struct Toast: Identifiable {
    let id = UUID()
    var message: LocalizedStringResource
    var undo: (@MainActor () async -> Void)?
}

/// The state of the app: the spaces, the one that is open and what is on screen.
@MainActor
@Observable
final class AppModel {
    enum Sheet: String, Identifiable {
        case welcome, settings, newSpace, record
        var id: String { rawValue }
    }

    let library: SpaceLibrary
    let sync: any SyncProvider
    let recorder: RecordingModel
    let unsaved: UnsavedNotes

    private(set) var spaces: [SpaceRef] = []
    private(set) var space: SpaceRef
    private(set) var store: SpaceStore

    var section: ListSection? = .recent
    var route: NoteRoute? { didSet { if route != oldValue { path = [] } } }
    /// Notes opened from links, over `route`.
    var path: [NoteRoute] = []
    var query = ""
    var isSearching = false
    var sheet: Sheet?
    var toast: Toast?
    var error: String?
    /// The screens that can show an error, the one on top last.
    @ObservationIgnored var screens: [UUID] = []
    /// Moves on every change to the space, so what lists it reads it again.
    private(set) var revision = 0

    /// Saves the note that is open, set by its screen.
    @ObservationIgnored var saveOpenNote: (@MainActor () async -> Void)?
    /// Turns editing of the open note on or off, set by its screen.
    var toggleEditing: (@MainActor () -> Void)?
    /// The note on screen.
    @ObservationIgnored weak var openNote: NoteModel?
    @ObservationIgnored private var seenOutsideChanges: Int
    @ObservationIgnored private var isInBackground = false
    @ObservationIgnored private var retrying: Task<Void, Never>?

    init(library: SpaceLibrary, space: SpaceRef, sync: any SyncProvider = LocalOnlySync()) {
        self.library = library
        self.sync = sync
        self.space = space
        store = library.store(for: space)
        recorder = RecordingModel(settings: library.settings)
        unsaved = UnsavedNotes(folder: library.unsaved)
        seenOutsideChanges = library.settings.outsideChanges
        spaces = library.spaces()
        library.settings.currentSpace = space.id
        sync.didChange = { [weak self] id in
            if id == self?.space.id { self?.revision += 1 }
        }
        recorder.app = self
    }

    /// Opens the library, with an empty space of its own on a new install.
    static func start(library: SpaceLibrary) async throws -> AppModel {
        let space = if let existing = library.defaultSpace() { existing } else {
            try await library.create(named: String(localized: "Personal", comment: "The name of the first space"))
        }
        let model = AppModel(library: library, space: space)
        if !library.settings.welcomed { model.sheet = .welcome }
        return model
    }

    /// The person read the welcome: the app writes under their name from now on.
    func welcome(person: String) async {
        setPerson(person)
        library.settings.welcomed = true
        sheet = nil
    }

    func setPerson(_ name: String) {
        guard name.trimmingCharacters(in: .whitespacesAndNewlines) != (library.settings.hasPerson ? library.settings.person : "") else { return }
        library.settings.person = name.trimmingCharacters(in: .whitespacesAndNewlines)
        store.setPerson(library.settings.person)
    }

    // MARK: Spaces

    func open(_ space: SpaceRef) async {
        guard space.id != self.space.id else { return }
        await saveOpenNote?()
        let previous = store
        self.space = space
        store = library.store(for: space)
        library.settings.currentSpace = space.id
        section = .recent
        route = nil
        query = ""
        toast = nil
        revision += 1
        await previous.release()
        await recorder.processPending()
    }

    func createSpace(named name: String, icon: String?) async -> Bool {
        do {
            var made = try await library.create(named: name)
            if let icon {
                let store = library.store(for: made)
                try await store.setIcon(icon)
                await store.release()
                library.settings.icons[made.id] = icon
                made.icon = icon
            }
            spaces = library.spaces()
            await open(made)
            return true
        } catch {
            show(error)
            return false
        }
    }

    func rename(_ space: SpaceRef, to name: String) async {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty, name != space.name else { return }
        await withStore(of: space) { try await $0.rename(to: name) }
    }

    func setIcon(_ icon: String?, of space: SpaceRef) async {
        await withStore(of: space) { try await $0.setIcon(icon) }
        library.settings.icons[space.id] = icon
        reloadSpaces()
    }

    /// Removes a space from this device. The last one stays: the app always has one open.
    func remove(_ space: SpaceRef) async {
        guard spaces.count > 1, !recorder.isBusy(with: space.id) else { return }
        if space.id == self.space.id, let other = spaces.first(where: { $0.id != space.id }) { await open(other) }
        do {
            try library.remove(space)
            unsaved.drop(space: space.id)
        } catch { show(error) }
        reloadSpaces()
    }

    private func withStore(of space: SpaceRef, _ work: (SpaceStore) async throws -> Void) async {
        let store = space.id == self.space.id ? store : library.store(for: space)
        do { try await work(store) } catch { show(error) }
        if space.id != self.space.id { await store.release() }
        reloadSpaces()
    }

    private func reloadSpaces() {
        spaces = library.spaces()
        if let current = spaces.first(where: { $0.id == space.id }) { space = current }
    }

    // MARK: Notes

    func newNote(title: String = "") {
        let into: ListSection = switch section {
        case .project, .tag: section ?? .recent
        default: .recent
        }
        route = .draft(UUID(), title: title, section: into)
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
    }

    func openNote(_ id: Node.ID) { route = .note(id) }

    /// Follows a `[[link]]`: opens its note, or starts one with that title when there is none.
    func follow(title: String) async {
        do {
            let next: NoteRoute = if let id = try await store.node(titled: title) { .note(id) } else {
                .draft(UUID(), title: title, section: .recent)
            }
            if route == nil { route = next } else { path.append(next) }
        } catch { show(error) }
    }

    /// Something was written to the space by this app.
    func changed() {
        revision += 1
        sync.localChange(in: space.id)
    }

    /// Deletes a note and offers to take it back.
    func delete(_ id: Node.ID, title: String) async {
        do {
            let store = store
            let isOpen = openNote?.node?.id == id
            if isOpen { await saveOpenNote?() }
            let change = try await store.delete(id)
            path.removeAll { $0 == .note(id) }
            // One just written is still under the route of its draft.
            if route == .note(id) || (isOpen && path.isEmpty) { route = nil } else if isOpen, case .draft = path.last { path.removeLast() }
            changed()
            UINotificationFeedbackGenerator().notificationOccurred(.success)
            var takeBack: (@MainActor () async -> Void)?
            if let change { takeBack = { [weak self] in await self?.undoDelete(change, in: store) } }
            toast = Toast(message: "Deleted “\(title)”", undo: takeBack)
            AccessibilityNotification.Announcement(String(localized: "Deleted “\(title)”")).post()
        } catch { show(error) }
    }

    private func undoDelete(_ change: Int64, in store: SpaceStore) async {
        do {
            try await store.undo(change)
            changed()
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
        } catch { show(error) }
    }

    func bringBack(_ note: DeletedNote) async {
        do {
            try await store.undo(note.change)
            changed()
            toast = Toast(message: "“\(note.title)” is back")
        } catch { show(error) }
    }

    // MARK: Text that is not saved yet

    /// Says that a save failed, once for each note: its text is kept and tried again.
    func couldNotSave(_ note: UnsavedNote, _ error: any Error) {
        let isNew = !unsaved.failed.contains(note.id)
        unsaved.fail(note.id)
        if isNew {
            self.error = String(localized: "“\(note.title)” is not in the space yet. Your text is kept on this device and Knode keeps trying.") + "\n\n" + error.localizedDescription
            UINotificationFeedbackGenerator().notificationOccurred(.error)
        }
        keepRetrying()
    }

    /// Writes the notes whose save failed, except the one that is open, which does it by itself.
    func retryUnsaved() async {
        for note in unsaved.notes.values where unsaved.failed.contains(note.id) && note.id != openNote?.key {
            guard let home = spaces.first(where: { $0.id == note.space }) else { continue }
            let isOpen = home.id == space.id
            let store = isOpen ? store : library.store(for: home)
            if let (node, _) = try? await store.write(note, known: unsaved.made[note.id], again: true), unsaved.notes[note.id] == note {
                unsaved.saved(note.id, as: node.id)
                toast = Toast(message: "“\(node.title)” is saved now")
                changed()
            }
            if !isOpen { await store.release() }
        }
        if !unsaved.failed.isEmpty { keepRetrying() }
    }

    private func keepRetrying() {
        guard retrying == nil else { return }
        retrying = Task { [weak self] in
            try? await Task.sleep(for: NoteModel.retry)
            self?.retrying = nil
            await self?.retryUnsaved()
        }
    }

    func show(_ error: any Error) {
        if error is CancellationError { return }
        self.error = error.localizedDescription
        UINotificationFeedbackGenerator().notificationOccurred(.error)
    }

    // MARK: Life of the app

    /// The app left the screen: what is written is saved, and every space is closed and stays closed
    /// until the app is back, so iOS can suspend it.
    func enterBackground() {
        isInBackground = true
        openNote?.keep()
        let application = UIApplication.shared
        var task = UIBackgroundTaskIdentifier.invalid
        let end = { @MainActor in
            guard task != .invalid else { return }
            application.endBackgroundTask(task)
            task = .invalid
        }
        task = application.beginBackgroundTask { [weak self] in
            // Out of time: the spaces close all the same. What was not saved is in its file.
            Task { @MainActor in
                await self?.closeSpaces()
                end()
            }
        }
        Task {
            await saveOpenNote?()
            await recorder.pauseProcessing()
            await closeSpaces()
            end()
        }
    }

    private func closeSpaces() async {
        guard isInBackground else { return }
        await library.gate.close()
        // The app came back meanwhile.
        if !isInBackground { library.gate.open() }
    }

    /// The app is in front again: what the share sheet saved meanwhile shows.
    func becomeActive() async {
        isInBackground = false
        library.gate.open()
        let outside = library.settings.outsideChanges
        if outside != seenOutsideChanges {
            seenOutsideChanges = outside
            reloadSpaces()
            revision += 1
        }
        await retryUnsaved()
        await sync.syncNow(space.id)
        await recorder.recoverInterrupted()
        await recorder.processPending()
    }

    /// `knode://node/<title>`, `knode://new` and `knode://record`.
    func open(_ url: URL) async {
        guard url.scheme == "knode", sheet == nil else { return }
        switch url.host() {
        case "node": if let title = InlineMarkdown.linkedTitle(url) { await follow(title: title) }
        case "new": newNote()
        case "record": sheet = .record
        default: break
        }
    }
}
