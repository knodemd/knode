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
    /// Moves on every change to the space, so what lists it reads it again.
    private(set) var revision = 0

    /// Saves the note that is open, set by its screen.
    @ObservationIgnored var saveOpenNote: (@MainActor () async -> Void)?
    /// Turns editing of the open note on or off, set by its screen.
    var toggleEditing: (@MainActor () -> Void)?
    @ObservationIgnored private var seenOutsideChanges: Int

    init(library: SpaceLibrary, space: SpaceRef, sync: any SyncProvider = LocalOnlySync()) {
        self.library = library
        self.sync = sync
        self.space = space
        store = library.store(for: space)
        recorder = RecordingModel(settings: library.settings)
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
        let previous = store
        store = library.store(for: space)
        Task { await previous.release() }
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
        guard spaces.count > 1 else { return }
        if space.id == self.space.id, let other = spaces.first(where: { $0.id != space.id }) { await open(other) }
        do { try library.remove(space) } catch { show(error) }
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
            let change = try await store.delete(id)
            if route == .note(id) { route = nil } else { path.removeAll { $0 == .note(id) } }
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

    func show(_ error: any Error) {
        if error is CancellationError { return }
        self.error = error.localizedDescription
        UINotificationFeedbackGenerator().notificationOccurred(.error)
    }

    // MARK: Life of the app

    /// The app left the screen: what is written is saved and the files of the space are let go, so
    /// iOS can suspend the app.
    func enterBackground() {
        let application = UIApplication.shared
        var task = UIBackgroundTaskIdentifier.invalid
        let end = { @MainActor in
            guard task != .invalid else { return }
            application.endBackgroundTask(task)
            task = .invalid
        }
        task = application.beginBackgroundTask { MainActor.assumeIsolated { end() } }
        Task {
            await saveOpenNote?()
            await recorder.pauseProcessing()
            await store.release()
            end()
        }
    }

    /// The app is in front again: what the share sheet saved meanwhile shows.
    func becomeActive() async {
        let outside = library.settings.outsideChanges
        if outside != seenOutsideChanges {
            seenOutsideChanges = outside
            reloadSpaces()
            revision += 1
        }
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
