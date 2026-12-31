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
    /// A note being started: it is written to the space once it has a title or text. A title it was
    /// opened with is not enough, unless the person asked for that note (`isWanted`).
    case draft(UUID, title: String, section: ListSection, isWanted: Bool = false)
}

/// A message at the bottom of the screen, with the way to take back what it says.
struct Toast: Identifiable {
    let id = UUID()
    var message: LocalizedStringResource
    var undo: (@MainActor () async -> Void)?
}

/// A note to put in a project, or to take out of one.
struct NoteToMove: Identifiable {
    var id: Node.ID
    var title: String
}

/// The state of the app: the spaces, the one that is open and what is on screen.
@MainActor
@Observable
final class AppModel {
    enum Sheet: String, Identifiable {
        case welcome, settings, newSpace, record, devices, sharing, connect, space, people, invitation
        var id: String { rawValue }
    }

    let library: SpaceLibrary
    let sync: SyncCenter
    let meaning: MeaningCenter
    let recorder: RecordingModel
    let unsaved: UnsavedNotes
    /// The Apple Watch. The one that listens since the launch takes the place of this one.
    var watch = WatchReceiver()

    /// The code of a link that opened the app, until the screen that asks about it takes it. Whoever
    /// has it can ask to come in: it is written down nowhere.
    var pairing: String?

    private(set) var spaces: [SpaceRef] = []
    private(set) var space: SpaceRef
    private(set) var store: SpaceStore

    var section: ListSection? = .recent
    /// The section took the place of one that was renamed or deleted: whoever is in the sidebar stays there.
    @ObservationIgnored var sectionIsReplaced = false
    var route: NoteRoute? { didSet { if route != oldValue { path = [] } } }
    /// Notes opened from links, over `route`.
    var path: [NoteRoute] = []
    var query = ""
    var isSearching = false
    /// Counts the searches started from outside the app: on an iPhone the list comes to the front.
    private(set) var searchesAsked = 0
    var sheet: Sheet?
    /// A note whose project is being chosen.
    var moving: NoteToMove?
    /// A note just deleted that some links still show.
    var linksLeft: LinksLeft?
    var toast: Toast?
    var error: String?
    /// The links that went on working when their server was removed: said like an error, with its own title.
    var linksGoOn = 0
    /// The screens that can show an error, the one on top last.
    var screens: [UUID] = []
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
    /// How many things iOS lets the app do now without opening it.
    @ObservationIgnored private var backgroundWork = 0
    /// The recordings being finished, and those iOS took the time back from.
    @ObservationIgnored private var errands: [UUID: UIBackgroundTaskIdentifier] = [:]
    @ObservationIgnored private var late: Set<UUID> = []
    /// What the person started and goes on with the app away.
    @ObservationIgnored private var continued: (any ContinuedWork)?
    @ObservationIgnored private var jobs = 0
    /// Whether iOS lets it: then the app says that the device can be locked.
    private(set) var keepsGoing = false
    @ObservationIgnored private var isOutOfTime = false
    @ObservationIgnored private var retrying: Task<Void, Never>?

    init(library: SpaceLibrary, space: SpaceRef, sync: SyncCenter? = nil, fetcher: (any ModelFetching)? = nil) {
        let sync = sync ?? SyncCenter(library: library)
        self.library = library
        self.sync = sync
        meaning = MeaningCenter(library: library, fetcher: fetcher)
        self.space = space
        store = library.store(for: space)
        recorder = RecordingModel(settings: library.settings)
        unsaved = UnsavedNotes(folder: library.unsaved)
        seenOutsideChanges = library.settings.outsideChanges
        spaces = library.spaces()
        library.settings.currentSpace = space.id
        sync.didChange = { [weak self] id in
            // Its name or its icon may be others now.
            self?.reloadSpaces()
            if id == self?.space.id { self?.revision += 1 }
            self?.meaning.wake()
        }
        meaning.app = self
        recorder.app = self
    }

    /// Opens the library, with an empty space of its own on a new install.
    static func start(library: SpaceLibrary, services: SyncServices = SyncServices(), fetcher: (any ModelFetching)? = nil) async throws -> AppModel {
        let space = if let existing = library.defaultSpace() { existing } else {
            try await library.create(named: firstSpaceName)
        }
        let model = AppModel(library: library, space: space, sync: SyncCenter(library: library, services: services), fetcher: fetcher)
        if !library.settings.welcomed { model.sheet = .welcome }
        return model
    }

    /// The person is done with the welcome: the app writes under their name from now on, in the
    /// space they named or in the one they brought.
    func welcome(person: String, space name: String? = nil) async {
        setPerson(person)
        reloadSpaces()
        if let name {
            // They asked for a space with this name: the empty one of a new install takes it, and no
            // other, such as one brought here before they changed their mind.
            if await isUntouched(space) { await rename(space, to: name) } else { guard await createSpace(named: name, icon: nil) else { return } }
        } else if let brought = spaces.first(where: { sync.carrier(of: $0.id) != nil }) {
            let first = space
            await open(brought)
            // Someone who can only read there keeps a space of their own to write in, and so does
            // one whose role is not known yet.
            if !library.settings.welcomed, first.id != brought.id, let role = sync.role(in: brought.id), role != .reader, await isUntouched(first) { await remove(first) }
        }
        library.settings.welcomed = true
        sheet = nil
    }

    static var firstSpaceName: String { String(localized: "Personal", comment: "The name of the first space") }

    /// Whether this is the empty space a new install starts with and nobody ever wrote in it or
    /// changed its name or icon, so that it can go once there is another. When it cannot be known,
    /// it stays.
    private func isUntouched(_ space: SpaceRef) async -> Bool {
        guard space.name == Self.firstSpaceName, library.settings.icons[space.id] == nil, sync.carrier(of: space.id) == nil, !unsaved.notes.values.contains(where: { $0.space == space.id }) else { return false }
        let store = library.store(for: space)
        let (notes, deleted) = (try? await store.recent(limit: 1), try? await store.deleted())
        await store.release()
        return notes?.isEmpty == true && deleted?.isEmpty == true
    }

    func setPerson(_ name: String) {
        guard name.trimmingCharacters(in: .whitespacesAndNewlines) != (library.settings.hasPerson ? library.settings.person : "") else { return }
        library.settings.person = name.trimmingCharacters(in: .whitespacesAndNewlines)
        store.setPerson(library.settings.person)
    }

    /// From the screen that connected this device: to the first of the spaces that came.
    func openConnected(_ ids: [SpaceRef.ID]) async {
        reloadSpaces()
        if let space = ids.lazy.compactMap({ id in self.spaces.first { $0.id == id } }).first { await open(space) }
        sheet = nil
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
        sync.localChange(in: space.id)
    }

    func setIcon(_ icon: String?, of space: SpaceRef) async {
        await withStore(of: space) { try await $0.setIcon(icon) }
        sync.localChange(in: space.id)
        library.settings.icons[space.id] = icon
        reloadSpaces()
    }

    /// Removes a space from this device. The last one stays: the app always has one open.
    func remove(_ space: SpaceRef) async {
        guard spaces.count > 1, !recorder.isBusy(with: space.id) else { return }
        if space.id == self.space.id, let other = spaces.first(where: { $0.id != space.id }) { await open(other) }
        do {
            try library.remove(space)
            sync.forget(space.id)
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

    func reloadSpaces() {
        spaces = library.spaces()
        if let current = spaces.first(where: { $0.id == space.id }) { space = current }
    }

    // MARK: Notes

    /// Off in a space the person may only read: nothing on screen offers to change it.
    var canWrite: Bool { sync.canWrite(in: space.id) }

    /// Calmly, for whoever tries: it is not an error.
    func sayReadOnly() { toast = Toast(message: "You can only read this space.") }

    /// With a title, a note the person asked for by its name.
    func newNote(title: String = "") {
        guard canWrite else { return sayReadOnly() }
        let into: ListSection = switch section {
        case .project, .tag: section ?? .recent
        default: .recent
        }
        route = .draft(UUID(), title: title, section: into, isWanted: !title.isEmpty)
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
    }

    func openNote(_ id: Node.ID) { route = .note(id) }

    /// The same in the space it is in, which may be another one.
    func openNote(_ id: Node.ID, in space: SpaceRef.ID) async {
        if space != self.space.id {
            guard let other = spaces.first(where: { $0.id == space }) else { return }
            await open(other)
        }
        sheet = nil
        openNote(id)
    }

    /// Starts a voice note from outside the app, in the space that is open. False when the person has
    /// to see the app first: to agree to record, to allow the microphone, or for what went wrong.
    func startVoiceNote() async -> Bool {
        guard recorder.canStartOutside, let space = recordingSpace else { return false }
        do { try await recorder.start(.voiceNote, title: RecordingModel.title(for: .voiceNote), in: space, project: nil) } catch { return false }
        // Control Center was over the app: it shows the recording when that closes.
        if !isInBackground, sheet == nil { sheet = .record }
        return recorder.isRecording
    }

    /// The same with the app open: on the screen of the recording, which asks for what is missing.
    func startVoiceNoteInApp() async {
        guard sheet != .welcome else { return }
        sheet = .record
        guard library.settings.recordingConsent, recorder.phase == .idle, let space = recordingSpace else { return }
        do { try await recorder.start(.voiceNote, title: RecordingModel.title(for: .voiceNote), in: space, project: nil) } catch { show(error) }
    }

    /// The space on screen, or the first one the person can write in.
    var recordingSpace: SpaceRef? { canWrite ? space : spaces.first { sync.canWrite(in: $0.id) } }

    /// Follows a `[[link]]`: opens its note, or starts one with that title when there is none.
    func follow(title: String) async {
        do {
            let found = try await store.node(titled: title)
            guard found != nil || canWrite else { toast = Toast(message: "There is no note called “\(title)”"); return }
            let next: NoteRoute = found.map { .note($0) } ?? .draft(UUID(), title: title, section: .recent)
            if route == nil { route = next } else { path.append(next) }
        } catch { show(error) }
    }

    /// Follows a reference to a note of another space: goes to that space and opens it there. It is
    /// looked up again, and nothing opens when it is gone since.
    func follow(_ target: CrossReference.Target) async {
        guard let there = library.spaces().first(where: { $0.id.uppercased() == target.space }) else { return }
        if there.id != space.id {
            let other = library.store(for: there)
            let isThere = (try? await other.node(target.node)) != nil
            await other.release()
            guard isThere else { return }
            await open(there)
        }
        if route == nil { route = .note(target.node) } else { path.append(.note(target.node)) }
    }

    /// Something was written to the space by this app.
    func changed() {
        revision += 1
        sync.localChange(in: space.id)
        meaning.wake()
    }

    private func replaceSection(_ section: ListSection) {
        guard section != self.section else { return }
        sectionIsReplaced = true
        self.section = section
    }

    func renameProject(_ project: Project, to name: String) async {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty, name != project.node.title else { return }
        do {
            // What was being written in its note goes first, or its title would come back.
            if openNote?.node?.id == project.id { await saveOpenNote?() }
            let renamed = try await store.update(project.id, title: name)
            if case .project(project.id, _) = section { replaceSection(.project(id: project.id, title: renamed.title)) }
            changed()
        } catch { show(error) }
    }

    /// Deletes a note and offers to take it back. The notes of a project stay, outside it.
    func delete(_ id: Node.ID, title: String) async {
        do {
            let (store, here) = (store, space.id)
            let isOpen = openNote?.node?.id == id
            if isOpen { await saveOpenNote?() }
            let change = try await store.delete(id)
            path.removeAll { $0 == .note(id) }
            // One just written is still under the route of its draft.
            if route == .note(id) || (isOpen && path.isEmpty) { route = nil } else if isOpen, case .draft = path.last { path.removeLast() }
            if case .project(id, _) = section { replaceSection(.recent) }
            changed()
            UINotificationFeedbackGenerator().notificationOccurred(.success)
            var takeBack: (@MainActor () async -> Void)?
            if let change { takeBack = { [weak self] in await self?.undoDelete(change, in: store) } }
            toast = Toast(message: "Deleted “\(title)”", undo: takeBack)
            AccessibilityNotification.Announcement(String(localized: "Deleted “\(title)”")).post()
            linksLeft = LinksLeft(title: title, links: sync.links(showing: id))
        } catch { show(error) }
    }

    private func undoDelete(_ change: Int64, in store: SpaceStore) async {
        do {
            try await store.undo(change)
            changed()
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
        } catch { show(error) }
    }

    /// Puts a note in a project and takes it out of any other, or out of all with nil, and offers to
    /// take it back.
    func move(_ note: NoteToMove, to project: (id: Node.ID, title: String)?) async {
        do {
            let store = store
            let wanted = project.map { [$0.id] } ?? []
            let before = try await store.move(note.id, to: wanted)
            guard before != wanted else { return }
            changed()
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            let undo: @MainActor () async -> Void = { [weak self] in
                do {
                    // One deleted meanwhile takes nothing back.
                    let projects = Set(try await store.projects().map(\.id))
                    try await store.move(note.id, to: before.filter(projects.contains))
                    self?.changed()
                } catch { self?.show(error) }
            }
            let message: LocalizedStringResource = if let project { "Moved to “\(project.title)”" } else { "“\(note.title)” is in no project now" }
            toast = Toast(message: message, undo: undo)
            AccessibilityNotification.Announcement(String(localized: message)).post()
        } catch { show(error) }
    }

    func bringBack(_ note: DeletedNote) async {
        do {
            _ = try await store.restore(note.id, to: note.version)
            changed()
            toast = Toast(message: "“\(note.title)” is back")
        } catch { show(error) }
    }

    /// Erases a deleted note for good. Ask first.
    func erase(_ note: DeletedNote) async {
        do {
            try await store.erase(note.id, version: note.version)
            changed()
            // Also where sync is off, whose links go on working on the server.
            let space = space.id
            Task { await sync.endLinksOfErased(in: space) }
        } catch {
            show(error)
            // The note may be back, or gone already: the list shows what there is now.
            changed()
        }
    }

    // MARK: Text that is not saved yet

    /// Says that a save failed, once for each note: its text is kept and tried again.
    func couldNotSave(_ note: UnsavedNote, _ error: any Error) {
        let isNew = !unsaved.failed.contains(note.id)
        unsaved.fail(note.id)
        if isNew, error as? StoreError == .readOnly {
            self.error = String(localized: "You can only read this space now, so “\(note.title)” can't be saved in it. Your text is kept on this device: copy it from the bar at the top.")
        } else if isNew {
            self.error = String(localized: "“\(note.title)” is not in the space yet. Your text is kept on this device and Knode keeps trying.") + "\n\n" + error.localizedDescription
            UINotificationFeedbackGenerator().notificationOccurred(.error)
        }
        keepRetrying()
    }

    /// Writes the notes whose save failed, except the one that is open, which does it by itself.
    func retryUnsaved() async {
        for note in unsaved.notes.values where unsaved.failed.contains(note.id) && note.id != openNote?.key && sync.canWrite(in: note.space) {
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
        if unsaved.failed.count > stranded.count { keepRetrying() }
    }

    /// Text written in spaces that can only be read now: nothing will save it there.
    var stranded: [UnsavedNote] {
        unsaved.notes.values.filter { unsaved.failed.contains($0.id) && !sync.canWrite(in: $0.space) }.sorted { $0.title < $1.title }
    }

    /// Hands that text to the person, who puts it where they want.
    func copyStranded() {
        let notes = stranded
        guard !notes.isEmpty else { return }
        UIPasteboard.general.string = notes.map { "# \($0.title)\n\n\($0.body)" }.joined(separator: "\n\n")
        for note in notes { unsaved.drop(note.id) }
        openNote?.discard()
        toast = Toast(message: "Copied. Paste it in a note of another space.")
        revision += 1
    }

    private func keepRetrying() {
        guard retrying == nil else { return }
        retrying = Task { [weak self] in
            try? await Task.sleep(for: NoteModel.retry)
            self?.retrying = nil
            await self?.retryUnsaved()
        }
    }

    /// Says how many links nothing on this device can end any more, over whatever screen is left.
    func sayLinksGoOn(_ count: Int) {
        guard count > 0 else { return }
        linksGoOn = count
        error = String(localized: "They can't be ended from this device any more. Use the same server again with your recovery phrase to see them.")
    }

    func show(_ error: any Error) {
        if error is CancellationError { return }
        self.error = error.localizedDescription
        UINotificationFeedbackGenerator().notificationOccurred(.error)
    }

    // MARK: Life of the app

    /// Where the person is, for a start after iOS ended the app.
    struct Place: Codable, Equatable {
        var space: SpaceRef.ID
        var section: ListSection
        /// The note that is open and those opened from its links, over it.
        var notes: [Node.ID]
    }

    private func rememberPlace() {
        var notes: [Node.ID] = []
        for route in [route].compactMap(\.self) + path {
            switch route {
            case .note(let id): notes.append(id)
            // One not written yet has nothing to go back to.
            case .draft(let id, _, _, _): if let made = unsaved.made[id] { notes.append(made) }
            }
        }
        library.settings.place = try? JSONEncoder().encode(Place(space: space.id, section: section ?? .recent, notes: notes))
    }

    /// Goes back to where the person was, unless something else is asked for already. What is gone
    /// since is left out.
    func restorePlace() async {
        guard let data = library.settings.place, let place = try? JSONDecoder().decode(Place.self, from: data) else { return }
        guard place.space == space.id, sheet == nil, section == .recent, route == nil, query.isEmpty else { return }
        switch place.section {
        case .project(let id, _):
            // It may have another name now.
            if let project = try? await store.projects().first(where: { $0.id == id }) { section = .project(id: id, title: project.node.title) }
        case .tag(let tag):
            if (try? await store.tags())?.contains(where: { $0.tag == tag }) == true { section = place.section }
        default: section = place.section
        }
        var notes: [NoteRoute] = []
        for id in place.notes {
            guard (try? await store.node(id)) != nil else { break }
            notes.append(.note(id))
        }
        route = notes.first
        path = Array(notes.dropFirst())
    }

    /// The app left the screen: what is written is saved, and every space is closed and stays closed
    /// until the app is back, so iOS can suspend it.
    func enterBackground() {
        isInBackground = true
        openNote?.keep()
        rememberPlace()
        let application = UIApplication.shared
        var task = UIBackgroundTaskIdentifier.invalid
        let end = { @MainActor in
            guard task != .invalid else { return }
            application.endBackgroundTask(task)
            task = .invalid
        }
        task = application.beginBackgroundTask { [weak self] in
            // Out of time: the spaces close all the same. What was not saved is in its file. Unless
            // iOS lets a download go on, which closes them itself.
            let stays = MainActor.assumeIsolated {
                let stays = self?.continued?.isGranted == true
                if !stays { self?.sync.stopTalking() }
                return stays
            }
            Task { @MainActor in
                if !stays { await self?.closeSpaces(now: true) }
                end()
            }
        }
        Task {
            // First, since iOS takes the graphics chip away at once.
            async let paused: Void = recorder.pauseProcessing()
            await saveOpenNote?()
            // A note just started is one of the space now.
            if isInBackground { rememberPlace() }
            await paused
            if isInBackground { await meaning.leave() }
            if isInBackground, continued?.isGranted != true { await sync.leave() }
            await closeSpaces()
            if sync.isOn { BackgroundSync.schedule() }
            if meaning.isReady || recorder.speech.state == .ready { BackgroundIndexing.schedule() }
            await sync.finishLeaving()
            end()
        }
    }

    /// Runs something long the person asked for, such as bringing their notes. If iOS lets it, it goes
    /// on with the device locked or another app in front, and iOS shows how far it is.
    func keepGoing(_ title: String, how: @escaping @MainActor () -> ContinuedStep, _ work: @MainActor () async -> Bool) async {
        jobs += 1
        // One more joins the one that goes on: it ends with the last.
        guard continued == nil, !isInBackground else {
            let isDone = await work()
            return await jobEnded(isDone)
        }
        let continued = sync.continuedWork()
        self.continued = continued
        continued.begin(title: title, mayStart: { [weak self] in self?.isInBackground == false }, stopped: { [weak self] in await self?.stopGoing() })
        let teller = Task { [weak self] in
            while !Task.isCancelled {
                if let self, keepsGoing != continued.isGranted { keepsGoing = continued.isGranted }
                continued.tell(how())
                try? await Task.sleep(for: .milliseconds(500))
            }
        }
        let isDone = await work()
        teller.cancel()
        await jobEnded(isDone)
    }

    private func jobEnded(_ isDone: Bool) async {
        jobs -= 1
        guard jobs == 0, let continued else { return }
        self.continued = nil
        keepsGoing = false
        if isInBackground {
            // As when the app left the screen, which waited for this.
            await sync.leave()
            await closeSpaces()
            await sync.finishLeaving()
        }
        continued.finish(isDone)
    }

    /// iOS takes the time back: the spaces close now, and what is left comes when the app is back.
    private func stopGoing() async {
        keepsGoing = false
        guard isInBackground else { return }
        sync.stopTalking()
        await sync.leave()
        await closeSpaces(now: true)
    }

    /// iOS lets the app work for a moment without opening it.
    func syncInBackground() async {
        guard isInBackground else { return }
        await workInBackground { await sync.syncInBackground() }
        BackgroundSync.schedule()
        await sync.finishLeaving()
    }

    /// The same while the device charges, to write down and index what waits.
    func indexInBackground() async {
        guard isInBackground, meaning.isReady || recorder.speech.state == .ready else { return }
        isOutOfTime = false
        await workInBackground {
            await recorder.processPending()
            if meaning.isReady, !isOutOfTime { await meaning.indexInBackground() }
        }
        BackgroundIndexing.schedule()
    }

    /// The time iOS gave is over. What is half written is kept for the next time.
    func stopIndexing() {
        isOutOfTime = true
        meaning.stopIndexing()
        if isInBackground { Task { await recorder.pauseProcessing() } }
    }

    /// Opens the spaces for a while, and closes them when nothing else needs them.
    private func workInBackground(_ work: () async -> Void) async {
        backgroundWork += 1
        library.gate.open()
        await work()
        backgroundWork -= 1
        if backgroundWork == 0 { await closeSpaces() }
    }

    /// Time to finish with a recording that was stopped, with the app away too: the spaces are open
    /// until it ends or iOS takes the time back.
    func beginErrand() -> UUID {
        let id = UUID()
        backgroundWork += 1
        library.gate.open()
        errands[id] = UIApplication.shared.beginBackgroundTask { [weak self] in
            Task { @MainActor in
                self?.late.insert(id)
                await self?.outOfTimeForWatch()
                // What still works on it stopped, and ends it. If it does not, iOS would end the app.
                try? await Task.sleep(for: .seconds(2))
                await self?.endErrand(id)
            }
        }
        return id
    }

    /// iOS started the app without opening it, and one that was ended had left a recording.
    func saveLeftSound() async {
        let errand = beginErrand()
        await recorder.recoverInterrupted()
        await recorder.shownOutside()
        await endErrand(errand)
    }

    func hasTime(_ errand: UUID) -> Bool { errands[errand] != nil && !late.contains(errand) }

    func endErrand(_ id: UUID) async {
        guard let task = errands.removeValue(forKey: id) else { return }
        late.remove(id)
        backgroundWork -= 1
        await closeSpaces()
        if isInBackground, meaning.isReady || recorder.speech.state == .ready { BackgroundIndexing.schedule() }
        UIApplication.shared.endBackgroundTask(task)
    }

    /// Where the recordings of the Apple Watch go: the space chosen for them, or the first one the
    /// person can write in, starting with the default one.
    var watchSpace: SpaceRef {
        let mine = spaces.filter { sync.canWrite(in: $0.id) }
        return mine.first { $0.id == library.settings.watchSpace } ?? mine.first { $0.id == library.defaultSpace()?.id } ?? mine.first ?? space
    }

    /// Tells the watch which space and projects there are.
    func tellWatch() async {
        guard watch.isPaired, !isInBackground else { return }
        let chosen = watchSpace
        let store = chosen.id == space.id ? store : library.store(for: chosen)
        let projects = try? await store.projects()
        if chosen.id != space.id { await store.release() }
        // One that could not be read is not one without projects.
        guard let projects else { return }
        watch.tell(WatchLink.Destination(
            space: chosen.id, spaceName: chosen.name,
            projects: projects.prefix(WatchLink.Destination.maxProjects).map { .init(id: $0.id, title: $0.node.title) }
        ))
    }

    /// Recordings came from the watch: they go into their space, and into text while there is time.
    /// What is half written goes on while the device charges, or when the app opens.
    func takeFromWatch() async {
        guard isInBackground else {
            await recorder.recoverInterrupted()
            await recorder.processPending()
            return
        }
        await workInBackground {
            await recorder.recoverInterrupted()
            await recorder.processPending()
        }
        BackgroundIndexing.schedule()
    }

    /// The time iOS gave for the watch is over: the spaces close, done or not. A recording that is
    /// not in one yet is still in its folder.
    func outOfTimeForWatch() async {
        guard isInBackground else { return }
        await recorder.pauseProcessing()
        guard continued?.isGranted != true else { return }
        await closeSpaces(now: true)
    }

    /// Closes the spaces unless something still works on them, which closes them when it ends. `now`
    /// closes them anyway, because iOS is about to suspend the app: that work waits for the app.
    private func closeSpaces(now: Bool = false) async {
        guard now || backgroundWork == 0 && continued?.isGranted != true else { return }
        guard isInBackground else { return }
        await library.gate.close()
        // The app came back meanwhile.
        if !isInBackground { library.gate.open() }
    }

    /// Pulling a list: as when the app comes back, and it ends when the round of sync does or after
    /// `limit`. The round goes on then, and what it brings shows when it comes.
    func refresh(limit: Duration = .seconds(10)) async {
        let round = Task { await sync.becomeActive() }
        // Beside it: a recording takes minutes to write down.
        Task { await becomeActive(syncs: false) }
        let (ended, end) = AsyncStream.makeStream(of: Void.self)
        let time = Task { try? await Task.sleep(for: limit); end.finish() }
        Task { await round.value; end.finish() }
        for await _ in ended {}
        time.cancel()
    }

    /// The app is in front again: what the share sheet saved meanwhile shows.
    func becomeActive(syncs: Bool = true) async {
        isInBackground = false
        library.gate.open()
        let outside = library.settings.outsideChanges
        if outside != seenOutsideChanges {
            seenOutsideChanges = outside
            reloadSpaces()
            revision += 1
        }
        recorder.cameToFront()
        await retryUnsaved()
        meaning.becomeActive()
        // Beside the rest: a slow server keeps nobody waiting.
        if syncs { Task { await sync.becomeActive() } }
        recorder.resumeSpeechModels()
        Task { await tellWatch() }
        await recorder.recoverInterrupted()
        await recorder.processPending()
    }

    /// From a long press on the icon: over whatever was open, except what must be finished first.
    func run(_ action: QuickAction) async {
        guard sheet != .welcome, sheet != .connect else { return }
        moving = nil
        switch action {
        case .newNote:
            sheet = nil
            newNote()
        case .search:
            sheet = nil
            query = ""
            isSearching = true
            searchesAsked += 1
        case .voiceNote: await startVoiceNoteInApp()
        }
    }

    /// `knode://node/<title>`, `knode://new`, `knode://record`, and `knode://pair#…`, the code of
    /// another device as the Camera reads it.
    func open(_ url: URL) async {
        guard url.scheme == "knode" else { return }
        // It only opens the screen that says which computer it is and asks. The first run has it too.
        if url.host() == "pair" {
            pairing = url.absoluteString
            if sheet != .welcome { sheet = .connect }
            return
        }
        guard sheet != .welcome else { return }
        // From the Lock Screen or a notice: over whatever sheet was open.
        if url.host() == "record", recorder.phase != .idle { sheet = .record; return }
        if let note = KnodeLink.note(from: url) { await openNote(note.id, in: note.space); return }
        guard sheet == nil else { return }
        switch url.host() {
        case "node": if let title = InlineMarkdown.linkedTitle(url) { await follow(title: title) }
        case "new": newNote()
        case "record": sheet = .record
        default: break
        }
    }
}
