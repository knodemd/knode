import Foundation
import KnodeCore
import Observation

/// A sheet over the main window.
enum SpaceSheet: Identifiable, Hashable {
    case newSpace
    case onboarding
    case onboardingReview(URL)
    /// Connect your AIs, on its own.
    case connectAgents
    /// Connect your things: the sources of a space, as big tiles.
    case connectSources
    case rename(URL)
    case icon(URL)
    /// Which agents may do what in the space.
    case access(URL)
    /// The folders that feed the space, and whether it captures.
    case folders(URL)
    /// Whether the space goes to other devices, and the people in it.
    case sync(URL)
    /// Recently Deleted: the notes of the space that can be brought back.
    case deleted(URL)

    var id: Self { self }
}

/// A space in the sidebar.
struct SpaceItem: Identifiable, Hashable {
    var url: URL
    var name: String
    var icon: String?
    /// The default space for agents and capture (`default_space` in `config.toml`).
    var isDefault: Bool
    /// The package is not where it was.
    var isMissing: Bool
    /// The example space, kept in memory.
    var isExample: Bool
    var id: URL { url }
}

/// What the detail of the main window shows: the open note, or the graph of the space.
enum MainMode: String, Hashable {
    case notes, graph
}

/// The state of the main window: the spaces, the node list, the search and the open note.
@MainActor
@Observable
final class AppModel {
    /// The spaces open now.
    private(set) var spaces: [Space] = []
    /// The spaces in the sidebar, open or not.
    private(set) var library: [SpaceLibrary.Entry] = []
    /// The default space for agents and capture.
    private(set) var defaultSpaceURL: URL?
    /// The sheet shown over the window, if any.
    var sheet: SpaceSheet?
    /// Whether the command palette is over the window.
    var isShowingPalette = false
    /// What just happened, said for a moment at the bottom of the window.
    let toasts = KToastCenter()

    /// Whether the window shows a sheet of its own overlays, which the views keep.
    var hasOverlay = false

    /// Whether something over the window waits for an answer.
    var isPresenting: Bool {
        sheet != nil || hasOverlay || noteToDelete != nil || linksLeft != nil || errorMessage != nil || spaceToRemove != nil
            || !incoming.files.isEmpty || projectToMove != nil || parentToChange != nil || isShowingDeletedNotes
    }

    /// Shows or hides the command palette. Never over something that waits for an answer.
    func togglePalette() {
        if isShowingPalette {
            isShowingPalette = false
            KFocus.giveBack()
        } else if !isPresenting {
            KFocus.remember()
            isShowingPalette = true
        }
    }

    /// Whether Connect your AIs can open now: never over another sheet, which may be busy (Get
    /// started importing, for one) and shows its own way there.
    var canShowConnectAgents: Bool { sheet == nil || sheet == .connectAgents }

    /// Opens Connect your AIs unless another sheet is open.
    func showConnectAgents() {
        if canShowConnectAgents { sheet = .connectAgents }
    }

    /// Whether Connect your things can open now: never over another sheet.
    var canShowConnectSources: Bool { sheet == nil || sheet == .connectSources }

    /// Opens Connect your things unless another sheet is open.
    func showConnectSources() {
        if canShowConnectSources { sheet = .connectSources }
    }

    /// Whether Connect your things opens by itself once, after a first-run sheet closes: Get
    /// started, Connect your AIs or a new space, once there is a space to connect things to.
    static func shouldOfferConnectSources(after closed: SpaceSheet?, now: SpaceSheet?, offered: Bool, hasSpace: Bool) -> Bool {
        guard !offered, hasSpace, now == nil, let closed else { return false }
        switch closed {
        case .onboarding, .onboardingReview, .connectAgents, .newSpace: return true
        default: return false
        }
    }
    /// The space the person asked to take off the sidebar, while they confirm.
    var spaceToRemove: SpaceItem?
    /// The files other apps gave, waiting for a space.
    let incoming = IncomingFiles()
    /// The project being moved to another space, while its sheet is open.
    var projectToMove: ProjectMoveModel?
    /// The same for its sheet, which stays while the project moves, so its result is seen.
    var shownProjectMove: ProjectMoveModel? {
        get { projectToMove }
        set { if projectToMove?.isBusy != true { projectToMove = newValue } }
    }
    /// The project or note whose project is being changed, while its sheet is open.
    var parentToChange: ParentChoice?
    /// The note the person asked to delete, while they confirm.
    var noteToDelete: NoteDeletion?
    /// A note just deleted that some links still show.
    var linksLeft: LinksLeft?
    /// The note deleted last in the selected space, which `undoDeleteNote()` brings back.
    private(set) var lastDeletedNote: NoteDeletion?
    private(set) var selectedSpaceID: Space.ID?
    /// The nodes shown in the list: every node newest first, or the search results.
    private(set) var nodes: [NodeSummary] = [] {
        didSet { if searchResults == nil { updateRecent() } }
    }
    /// The most recent notes, without the project nodes the projects list shows. A search leaves
    /// them as they are.
    private(set) var recentNotes: [NodeSummary] = []
    /// The recent notes by when they changed, as the sidebar shows them.
    private(set) var recentGroups: [NoteDateGroup] = []
    /// Whether the notes of the selected space have been read, so none means none.
    private(set) var hasLoadedNotes = false

    private func updateRecent() {
        recentNotes = projects.isEmpty ? nodes : nodes.filter { $0.kind != NodeKind.project }
        recentGroups = NoteDateGroup.groups(of: recentNotes)
    }
    /// The most nodes the store of the selected space lists, or nil when it lists them all.
    private(set) var listLimit: Int?
    /// The projects of the selected space, by title.
    private(set) var projects: [ProjectSummary] = [] {
        didSet { if projects != oldValue, searchResults == nil { updateRecent() } }
    }
    /// Whether the sidebar lists the projects or the most recent notes.
    var listMode: SidebarListMode = .projects
    /// The project whose page and notes are shown, if any.
    private(set) var selectedProjectID: Node.ID?
    /// The notes of the selected project, most recently changed first.
    private(set) var projectNotes: [NodeSummary] = []

    var selectedProject: ProjectSummary? {
        selectedProjectID.flatMap { id in projects.first { $0.id == id } }
    }

    /// Whether the sidebar shows projects: the space has some and no search is running.
    var showsProjects: Bool {
        !projects.isEmpty && listMode == .projects && searchResults == nil
    }

    /// Shows a project's page and notes, or the list of projects with `nil`.
    func selectProject(_ id: Node.ID?) async {
        selectedProjectID = id
        projectNotes = []
        if id != nil { await openNode(nil) }
        await reloadProjectNotes()
    }

    /// Whether projects of the selected space can move: not those of the example space, which is
    /// kept in memory, and only when there is another space.
    var canMoveProjects: Bool {
        guard !isReadOnly, let space = selectedSpaceID, !exampleSpaceIDs.contains(space) else { return false }
        return !moveDestinations.isEmpty
    }

    /// The spaces something can be put into: a shared one the person can only read is not among them.
    var writableSpaces: [SpaceItem] {
        sidebarSpaces.filter { !$0.isExample && !$0.isMissing && sync?.isReadOnly($0.url) != true }
    }

    private var moveDestinations: [SpaceItem] {
        writableSpaces.filter { $0.url.standardizedFileURL != selectedSpace?.url?.standardizedFileURL }
    }

    /// Opens the sheet that moves a project to another space.
    func askToMove(_ project: ProjectSummary) {
        guard canMoveProjects, let space = selectedSpace, let url = space.url,
              let store = store(for: space.id) as? any ProjectMovingStore else { return }
        let syncs = sync?.entry(for: url).map { !$0.isGone } ?? false
        let move = ProjectMoveModel(project: project, space: space, url: url, destinations: moveDestinations, syncs: syncs, store: store)
        move.didChange = { [weak self] in if self?.selectedSpaceID == space.id { await self?.reload() } }
        projectToMove = move
    }

    /// Whether the project a node is part of can be changed.
    var canChangeParent: Bool {
        guard !isReadOnly, let space = selectedSpaceID else { return false }
        return !projects.isEmpty && !exampleSpaceIDs.contains(space) && mapStore(for: space) != nil
    }

    /// Opens the sheet that changes the project a project or a note is part of.
    func askForParent(of node: Node.ID, title: String) async {
        guard canChangeParent, let space = selectedSpaceID, let store = mapStore(for: space) else { return }
        let known = Set(projects.map(\.id))
        let links = (try? await store.links(of: node, in: space)) ?? []
        let parent = projects.first { $0.id == node }?.parent
            ?? links.first { $0.outgoing && $0.kind == ParentChoice.partOf && known.contains($0.to) }?.to
        guard space == selectedSpaceID else { return }
        let choice = ParentChoice(node: node, title: title, parent: parent, projects: projects, space: space, store: store)
        choice.didChange = { [weak self] in if self?.selectedSpaceID == space { await self?.reload() } }
        parentToChange = choice
    }

    private func reloadProjectNotes() async {
        guard let project = selectedProjectID, let space = selectedSpaceID else {
            projectNotes = []
            return
        }
        do {
            let notes = try await store(for: space).projectNotes(project, in: space)
            guard space == selectedSpaceID, project == selectedProjectID else { return }
            projectNotes = notes
        } catch {
            errorMessage = error.localizedDescription
        }
    }
    /// The results of the current search, with how each note was found; `nil` while not searching.
    private(set) var searchResults: SearchResults?
    private(set) var editor: NoteEditorModel? {
        didSet {
            if editor !== oldValue {
                makeHistory()
                makeLinks()
                makeAttachments()
            }
        }
    }
    /// The history of the open note.
    private(set) var history: NoteHistoryModel?
    /// Whether the history of the open note is shown.
    var isShowingHistory = false {
        didSet {
            if isShowingHistory, !oldValue {
                isShowingLinks = false
                isShowingAttachments = false
                Task { await history?.load() }
            }
        }
    }
    /// The links and backlinks of the open note.
    private(set) var links: NoteLinksModel?
    /// Whether the links of the open note are shown, in place of its history.
    var isShowingLinks = false {
        didSet {
            if isShowingLinks, !oldValue {
                isShowingHistory = false
                isShowingAttachments = false
                Task { await links?.load() }
            }
        }
    }
    /// The files attached to the open note.
    private(set) var attachments: NoteAttachmentsModel?
    /// The notes of the selected space whose file was deleted from its live Markdown folder.
    private(set) var deletedNotes: DeletedNotesModel?
    /// Whether the sheet that asks what to do with them is shown.
    var isShowingDeletedNotes = false
    /// Whether the attachments of the open note are shown, in place of its links or history.
    var isShowingAttachments = false {
        didSet {
            if isShowingAttachments, !oldValue {
                isShowingHistory = false
                isShowingLinks = false
                Task { await attachments?.load() }
            }
        }
    }
    /// The board of the open note, when it is a canvas.
    private(set) var canvas: CanvasModel?
    /// The note list and editor, or the graph.
    var mode: MainMode = .notes {
        didSet { if mode != oldValue { modeDidChange() } }
    }
    /// The graph of the selected space, while it is shown or was last.
    private(set) var graph: GraphModel?
    var errorMessage: String?

    /// The spaces opened most recently, newest first.
    private(set) var recentSpaceURLs: [URL] = []

    var selectedSpace: Space? { spaces.first { $0.id == selectedSpaceID } }

    /// True when the selected space is the example space, kept in memory.
    /// Sync on this Mac, when the app has it.
    @ObservationIgnored var sync: SyncModel?
    /// The devices of the person, beside `sync`.
    @ObservationIgnored var devices: DevicesModel?

    /// An invitation to open, such as one the system handed over.
    var invitation: OpenInviteModel?
    /// The note a link to share is made for.
    var noteToShare: NoteDeletion?
    /// Whether a server of the person makes links to notes.
    var canShareNotes: Bool { !isShowingExample && sync?.sharesNotes.isEmpty == false }

    /// A device to connect, asked for away from the settings.
    var connectingDevice: ConnectDeviceModel?

    /// The start of connecting a device. Spaces no agent may read stay here unless the person says otherwise.
    func connectDevice(agents: AgentsModel) -> ConnectDeviceModel? {
        guard let devices else { return nil }
        let items = sidebarSpaces.filter { !$0.isExample && !$0.isMissing }
        return ConnectDeviceModel(devices: devices, spaces: items.map { DeviceSpace(url: $0.url, name: $0.name, icon: $0.icon, isDefault: $0.isDefault) }) {
            await ConnectSources.keptFromAgents(items, agents: agents)
        }
    }

    /// Opens the link of an invitation. The link is a secret: it is not written anywhere.
    func openInvitation(_ link: String) {
        guard let sync else { return }
        invitation = OpenInviteModel(link: link, sync: sync)
    }

    /// Whether the person may only read the selected space, because of their role in it.
    var isReadOnly: Bool { sync?.isReadOnly(selectedSpace?.url) ?? false }

    var isShowingExample: Bool {
        selectedSpaceID.map(exampleSpaceIDs.contains) ?? false
    }

    var selectedNodeID: Node.ID? {
        get { editor?.nodeID }
        set { Task { await openNode(newValue) } }
    }

    var searchText = "" {
        didSet { if searchText != oldValue { scheduleSearch() } }
    }

    /// How the toolbar search finds notes: by words, by meaning or both. Remembered between
    /// launches.
    var searchMode: SearchMode = .hybrid {
        didSet {
            guard searchMode != oldValue else { return }
            preferences?.set(searchMode.rawValue, forKey: Self.searchModeKey)
            if !searchText.isEmpty { scheduleSearch() }
        }
    }

    @ObservationIgnored private let store: any SpaceStore
    @ObservationIgnored private let exampleStore: any SpaceStore
    @ObservationIgnored private let recentSpaces: RecentSpaces?
    @ObservationIgnored private let spaceLibrary: SpaceLibrary?
    @ObservationIgnored let settings: any KnodeSettings
    @ObservationIgnored private var exampleSpaceIDs: Set<Space.ID> = []
    @ObservationIgnored private let preferences: UserDefaults?
    static let searchModeKey = "KnodeSearchMode"
    @ObservationIgnored private let searchDelay: Duration
    @ObservationIgnored private let saveDelay: Duration
    @ObservationIgnored private var pendingSearch: Task<Void, Never>?
    @ObservationIgnored private var pendingReload: Task<Void, Never>?
    @ObservationIgnored private var changesTask: Task<Void, Never>?

    /// - Parameters:
    ///   - store: where spaces are read and written: the Knode core in the app.
    ///   - exampleStore: where the example space lives, in memory.
    ///   - recentSpaces: where the recent spaces are remembered; `nil` remembers nothing.
    ///   - library: where the spaces of the sidebar are kept; `nil` keeps them in memory.
    ///   - settings: the default space and the spaces folder, shared with the `knode` command.
    ///   - preferences: where the search mode is remembered; `nil` remembers nothing.
    init(
        store: any SpaceStore,
        exampleStore: any SpaceStore = PreviewSpaceStore(),
        recentSpaces: RecentSpaces? = nil,
        library: SpaceLibrary? = nil,
        settings: any KnodeSettings = MemoryKnodeSettings(),
        preferences: UserDefaults? = nil,
        searchDelay: Duration = .milliseconds(200),
        saveDelay: Duration = .milliseconds(600)
    ) {
        self.store = store
        self.exampleStore = exampleStore
        self.recentSpaces = recentSpaces
        self.spaceLibrary = library
        self.settings = settings
        self.preferences = preferences
        searchMode = preferences?.string(forKey: Self.searchModeKey).flatMap(SearchMode.init(rawValue:)) ?? .hybrid
        self.searchDelay = searchDelay
        self.saveDelay = saveDelay
        recentSpaceURLs = recentSpaces?.urls ?? []
        defaultSpaceURL = try? settings.defaultSpace()
        if let library {
            if !library.hasBeenSaved {
                // The first time, the sidebar lists the spaces Knode already knows.
                let known = [defaultSpaceURL].compactMap { $0 } + settings.knownSpaces() + recentSpaceURLs + settings.spacesInFolder()
                for url in known where FileManager.default.fileExists(atPath: url.path(percentEncoded: false)) {
                    library.add(url)
                }
                library.markSaved()
            } else {
                // Spaces made since outside the app: from the command line, by an agent or an import.
                library.addKnown([defaultSpaceURL].compactMap { $0 } + settings.knownSpaces())
            }
            self.library = library.entries
        }
        let changes = store.changes()
        changesTask = Task { [weak self] in
            for await change in changes {
                await self?.apply(change)
            }
        }
    }

    // MARK: Spaces

    func openSpace(at url: URL) async {
        await show(remembering: url) { try await self.store.openSpace(at: url) }
    }

    /// Creates `<folder>/<name>.knode` and opens it; with `makeDefault`, agents and capture write
    /// to it from now on.
    func createSpace(named name: String, in folder: URL, makeDefault: Bool = false, setupProjects: Bool = false) async {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else {
            errorMessage = SpaceStoreError.invalid(String(localized: "a space needs a name")).localizedDescription
            return
        }
        // The space keeps the name as typed, also what a file name cannot hold.
        let url = folder.appending(path: KnodeCore.packageName(name: name), directoryHint: .isDirectory)
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        } catch {
            errorMessage = error.localizedDescription
            return
        }
        let existingIDs = Set(spaces.map(\.id))
        await show(remembering: url) { try await self.store.createSpace(at: url, name: name) }
        if makeDefault, let space = selectedSpace, space.url?.standardizedFileURL == url.standardizedFileURL {
            setDefaultSpace(url)
        }
        if setupProjects, let space = selectedSpace, !existingIDs.contains(space.id),
           space.url?.standardizedFileURL == url.standardizedFileURL {
            sheet = .folders(url)
        }
    }

    func createSpace(at url: URL) async {
        let name = url.deletingPathExtension().lastPathComponent
        await show(remembering: url) { try await self.store.createSpace(at: url, name: name) }
    }

    /// Opens the example space: example notes kept in memory, never written to disk.
    func openExampleSpace() async {
        await show {
            let space = try await self.exampleStore.openSpace(at: SpacePanels.exampleURL)
            self.exampleSpaceIDs.insert(space.id)
            return space
        }
    }

    func clearRecentSpaces() {
        recentSpaces?.clear()
        recentSpaceURLs = []
    }

    func selectSpace(_ id: Space.ID?) async {
        guard id != selectedSpaceID else { return }
        await editor?.save()
        selectedSpaceID = id
        noteToDelete = nil
        lastDeletedNote = nil
        editor = nil
        canvas = nil
        selectedProjectID = nil
        projectNotes = []
        searchResults = nil
        projects = []
        nodes = []
        hasLoadedNotes = false
        if graph?.spaceID != id {
            await graph?.flush()
            graph = nil
        }
        if mode == .graph { modeDidChange() }
        searchText = ""
        pendingSearch?.cancel()
        await reload()
        await makeDeletedNotes()
    }

    /// Asks the selected space for the notes whose file was deleted from its Markdown folder.
    private func makeDeletedNotes() async {
        isShowingDeletedNotes = false
        guard let space = selectedSpaceID, let store = store(for: space) as? any DeletedNotesStore & SpaceStore else {
            deletedNotes = nil
            return
        }
        let model = DeletedNotesModel(spaceID: space, store: store)
        model.onChange = { [weak self] in await self?.reload() }
        deletedNotes = model
        await model.load()
    }

    /// The spaces in the sidebar: the library, then the example space while it is open.
    var sidebarSpaces: [SpaceItem] {
        var items = library.map { entry in
            let open = spaces.first { $0.url?.standardizedFileURL == entry.url }
            return SpaceItem(
                url: entry.url,
                name: open?.name ?? entry.name,
                icon: open.map(\.icon) ?? entry.icon,
                isDefault: entry.url == defaultSpaceURL?.standardizedFileURL,
                isMissing: entry.isMissing,
                isExample: false
            )
        }
        for space in spaces where exampleSpaceIDs.contains(space.id) {
            items.append(SpaceItem(url: SpacePanels.exampleURL, name: space.name, icon: space.icon, isDefault: false, isMissing: false, isExample: true))
        }
        return items
    }

    /// The spaces whose recordings the app transcribes and summarises: the open ones, and the
    /// default space, where connectors such as Voice Memos write.
    var recordingSpaceURLs: [URL] {
        var urls: [URL] = []
        let open = spaces.filter { !exampleSpaceIDs.contains($0.id) }.compactMap { $0.url?.standardizedFileURL }
        for url in open + [defaultSpaceURL?.standardizedFileURL].compactMap({ $0 }) where !urls.contains(url) {
            urls.append(url)
        }
        return urls
    }

    /// The sidebar item of the selected space.
    var selectedSpaceURL: URL? {
        guard let space = selectedSpace else { return nil }
        return exampleSpaceIDs.contains(space.id) ? SpacePanels.exampleURL : space.url?.standardizedFileURL
    }

    /// Switches to a space of the sidebar, opening it if needed.
    func selectSpace(at url: URL?) async {
        guard let url else { return }
        if let open = space(at: url) {
            await selectSpace(open.id)
        } else if url == SpacePanels.exampleURL {
            await openExampleSpace()
        } else {
            await openSpace(at: url)
        }
    }

    /// Switches to the space at this place in the sidebar, counting from 1 (Command-1 to 9).
    func selectSpace(number: Int) async {
        let items = sidebarSpaces
        guard items.indices.contains(number - 1) else { return }
        await selectSpace(at: items[number - 1].url)
    }

    /// Where the space with this id is, among those in the sidebar, open or not.
    func knownSpaceURL(_ id: Space.ID) -> URL? {
        if let open = spaces.first(where: { $0.id == id })?.url { return open }
        return sidebarSpaces.first { item in
            guard !item.isExample, !item.isMissing,
                  let data = try? Data(contentsOf: item.url.appending(path: "manifest.json")),
                  let manifest = try? JSONDecoder().decode(ProjectMoveSpace.self, from: data) else { return false }
            return manifest.id == id
        }?.url
    }

    /// The open space at a sidebar URL.
    func space(at url: URL) -> Space? {
        if url == SpacePanels.exampleURL { return spaces.first { exampleSpaceIDs.contains($0.id) } }
        return spaces.first { $0.url?.standardizedFileURL.path(percentEncoded: false) == url.standardizedFileURL.path(percentEncoded: false) && !exampleSpaceIDs.contains($0.id) }
    }

    /// The projects of a space of the sidebar, opened in the store if needed without selecting it.
    func projects(inSpaceAt url: URL) async -> [ProjectSummary] {
        do {
            let space: Space = if let open = space(at: url) { open } else { try await store.openSpace(at: url) }
            return try await store(for: space.id).projects(in: space.id)
        } catch {
            return []
        }
    }

    /// Whether a space of the sidebar writes minutes for its recordings (`recordings.summaries`):
    /// on unless it says `off`, and on when it cannot be read.
    func recordingSummaries(inSpaceAt url: URL) async -> Bool {
        do {
            let space: Space = if let open = space(at: url) { open } else { try await store.openSpace(at: url) }
            guard let recordings = store(for: space.id) as? any RecordingStore else { return true }
            return try await recordings.recordingSummariesEnabled(in: space.id)
        } catch {
            return true
        }
    }

    /// Turns minutes on or off for a space's recordings, through the space settings.
    func setRecordingSummaries(_ enabled: Bool, inSpaceAt url: URL) async throws {
        let space: Space = if let open = space(at: url) { open } else { try await store.openSpace(at: url) }
        guard let recordings = store(for: space.id) as? any RecordingStore else {
            throw SpaceStoreError.unsupported(String(localized: "this space keeps no recordings"))
        }
        try await recordings.setRecordingSummariesEnabled(enabled, in: space.id)
    }

    /// Renames a space: its name in `manifest.json`. The package keeps its file name.
    func renameSpace(at url: URL, to name: String) async {
        do {
            let space = try await openedSpace(at: url)
            let renamed = try await store(for: space.id).renameSpace(space.id, to: name)
            update(space.id) { $0.name = renamed.name }
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    /// Sets the icon of a space, one emoji, or removes it with `nil`.
    func setIcon(_ icon: String?, forSpaceAt url: URL) async {
        do {
            let icon = try SpaceIcon.normalized(icon)
            let space = try await openedSpace(at: url)
            try await store(for: space.id).setIcon(icon, of: space.id)
            update(space.id) { $0.icon = icon }
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    /// Adds the spaces made outside the app since launch (the command line, an agent, an import)
    /// that the person has not taken off the list, and notes a new default space.
    func refreshKnownSpaces() {
        // The day may have changed since the notes were grouped.
        if searchResults == nil { updateRecent() }
        guard let spaceLibrary else { return }
        defaultSpaceURL = try? settings.defaultSpace()
        spaceLibrary.addKnown([defaultSpaceURL].compactMap { $0 } + settings.knownSpaces())
        let entries = spaceLibrary.entries
        if entries != library { library = entries }
    }

    /// Takes a space off the sidebar and closes it. Its files stay where they are. With `forget`,
    /// it also leaves the spaces Knode knows (`config.toml`), so capture no longer writes to it.
    func removeFromList(_ url: URL, forget: Bool = false) async {
        if forget, url != SpacePanels.exampleURL {
            do {
                try settings.forgetSpace(url)
                reloadDefaultSpace()
            } catch {
                errorMessage = error.localizedDescription
                return
            }
        }
        if let space = space(at: url) {
            if space.id == selectedSpaceID {
                await editor?.save()
                await selectSpace(nil)
            }
            spaces.removeAll { $0.id == space.id }
            if exampleSpaceIDs.remove(space.id) != nil {
                await exampleStore.closeSpace(space.id)
            } else {
                await store.closeSpace(space.id)
            }
        }
        spaceLibrary?.remove(url)
        library.removeAll { $0.url.standardizedFileURL.path(percentEncoded: false) == url.standardizedFileURL.path(percentEncoded: false) }
    }

    /// Close the imported package before moving it, regardless of a caller's URL directory hint.
    /// Recent bookmarks are removed before the move so they cannot resurrect an archived copy.
    func prepareToArchiveImport(_ url: URL) async throws {
        let target = URL(filePath: url.path(percentEncoded: false), directoryHint: .isDirectory).standardizedFileURL
        await removeFromList(target, forget: true)
        guard space(at: target) == nil else {
            throw SpaceStoreError.invalid(String(localized: "The imported space could not be closed. It has not been archived."))
        }
        recentSpaces?.remove(target)
        recentSpaceURLs = recentSpaces?.urls ?? []
    }

    /// Makes a space the default for agents and capture (`default_space` in `config.toml`), or
    /// leaves none with `nil`.
    func setDefaultSpace(_ url: URL?) {
        do {
            try settings.setDefaultSpace(url)
            defaultSpaceURL = try settings.defaultSpace()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    /// Reads the default space again, as the `knode` command may have changed it.
    func reloadDefaultSpace() {
        defaultSpaceURL = try? settings.defaultSpace()
    }

    private func openedSpace(at url: URL) async throws -> Space {
        if let space = space(at: url) { return space }
        await openSpace(at: url)
        guard let space = space(at: url) else { throw SpaceStoreError.notASpace(url) }
        return space
    }

    /// Changes an open space here and in the sidebar.
    private func update(_ id: Space.ID, _ change: (inout Space) -> Void) {
        guard let index = spaces.firstIndex(where: { $0.id == id }) else { return }
        change(&spaces[index])
        let space = spaces[index]
        guard !exampleSpaceIDs.contains(id), let url = space.url else { return }
        remember(space, at: url)
    }

    /// Puts a space on the sidebar list, with its name and icon as they are now.
    private func remember(_ space: Space, at url: URL) {
        let url = url.standardizedFileURL
        spaceLibrary?.add(url, name: space.name, icon: .some(space.icon))
        if let index = library.firstIndex(where: { $0.url == url }) {
            library[index].name = space.name
            library[index].icon = space.icon
            library[index].isMissing = false
        } else {
            library.append(SpaceLibrary.Entry(url: url, name: space.name, icon: space.icon))
        }
    }

    private func show(remembering url: URL? = nil, _ open: @escaping () async throws -> Space) async {
        do {
            let space = try await open()
            if let index = spaces.firstIndex(where: { $0.id == space.id }) {
                spaces[index] = space
            } else {
                spaces.append(space)
            }
            if !exampleSpaceIDs.contains(space.id), let url = space.url ?? url {
                remember(space, at: url)
                // Known to Knode, so capture routes conversations over its folders. Opening the
                // space never fails for this.
                try? settings.rememberSpace(url)
                if let recentSpaces {
                    recentSpaces.add(url)
                    recentSpaceURLs = recentSpaces.urls
                }
            }
            await selectSpace(space.id)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    /// The store that holds a space: the example store for the example space.
    private func store(for space: Space.ID) -> any SpaceStore {
        exampleSpaceIDs.contains(space) ? exampleStore : store
    }

    /// The audio of a note: its own when it is a recording, that of the recording it was made from
    /// when it is a transcript.
    func recordingAudio(of node: Node.ID, kind: String, in space: Space.ID) async -> PlayableAudio? {
        guard let backend = store(for: space) as? any RecordingsBackend else { return nil }
        var recording = node
        if kind == PlayableAudio.transcriptKind {
            let links = (try? await mapStore(for: space)?.links(of: node, in: space)) ?? []
            guard let source = links.first(where: { $0.outgoing && $0.kind == "derived-from" })?.to else { return nil }
            recording = source
        } else if StoredRecording.Kind(rawValue: kind) == nil {
            return nil
        }
        guard let stored = try? await backend.recording(recording, in: space) else { return nil }
        var tracks: [(name: String, url: URL)] = []
        for track in stored.tracks {
            if let url = try? await backend.attachmentURL(named: track.name, of: recording, in: space) { tracks.append((track.name, url)) }
        }
        return tracks.isEmpty ? nil : PlayableAudio(tracks: tracks)
    }

    // MARK: Nodes

    /// Reloads the list: every node, or the results for the current search.
    func reload() async {
        guard let space = selectedSpaceID else {
            searchResults = nil
            nodes = []
            return
        }
        let query = searchText.trimmingCharacters(in: .whitespacesAndNewlines)
        let mode = searchMode
        do {
            let spaceStore = store(for: space)
            let results: SearchResults?
            let list: [NodeSummary]
            var limit = listLimit
            if query.isEmpty {
                results = nil
                list = try await spaceStore.listNodes(in: space)
                limit = await spaceStore.listLimit(in: space)
            } else {
                let found = try await spaceStore.search(query, mode: mode, in: space)
                results = found
                list = found.hits.map(\.summary)
            }
            // A newer search or another space may have started meanwhile.
            guard space == selectedSpaceID, query == searchText.trimmingCharacters(in: .whitespacesAndNewlines), mode == searchMode else { return }
            searchResults = results
            nodes = list
            if query.isEmpty { hasLoadedNotes = true }
            listLimit = limit
            if query.isEmpty {
                let found = (try? await spaceStore.projects(in: space)) ?? []
                guard space == selectedSpaceID else { return }
                projects = found
                if let selected = selectedProjectID, !found.contains(where: { $0.id == selected }) {
                    selectedProjectID = nil
                }
                await reloadProjectNotes()
            }
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private func scheduleSearch() {
        pendingSearch?.cancel()
        let delay = searchDelay
        pendingSearch = Task { [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled else { return }
            await self?.reload()
        }
    }

    func openNode(_ id: Node.ID?) async {
        guard id != editor?.nodeID else { return }
        await editor?.save()
        guard let id, let space = selectedSpaceID else {
            editor = nil
            canvas = nil
            return
        }
        do {
            let spaceStore = store(for: space)
            let node = try await spaceStore.node(id, in: space)
            guard space == selectedSpaceID else { return }
            await canvas?.flush()
            canvas?.forgetUndo()
            canvas = makeCanvas(for: node, in: space)
            let opened = await makeEditor(node, in: space)
            guard space == selectedSpaceID else { return }
            editor = opened
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    // MARK: Going places

    /// The home of the open space: no note, project or graph.
    func goHome() async {
        mode = .notes
        searchText = ""
        await openNode(nil)
        await selectProject(nil)
    }

    /// Whether the home of the open space is what shows.
    var isHome: Bool { mode == .notes && editor == nil && selectedSpace != nil && (selectedProject == nil || !showsProjects) }

    /// Opens a note, also from the graph or from another open space.
    func goToNote(_ id: Node.ID, in space: Space.ID? = nil) async {
        if let space, space != selectedSpaceID { await selectSpace(space) }
        mode = .notes
        await openNode(id)
    }

    /// Opens the page of a project and its notes in the sidebar.
    func goToProject(_ id: Node.ID) async {
        mode = .notes
        searchText = ""
        listMode = .projects
        await selectProject(id)
    }

    /// The notes `words` find in every open space, those of the selected one first. The sidebar
    /// and its own search stay as they are.
    func findEverywhere(_ words: String, limit: Int = 8) async -> [FoundNote] {
        var found: [FoundNote] = []
        for space in spaces.filter({ $0.id == selectedSpaceID }) + spaces.filter({ $0.id != selectedSpaceID }) {
            guard !Task.isCancelled else { break }
            let hits = (try? await store(for: space.id).search(words, mode: searchMode, in: space.id))?.hits ?? []
            found += hits.prefix(space.id == selectedSpaceID ? limit : 3).map { FoundNote(hit: $0, space: space) }
        }
        return found
    }

    /// Creates an empty note at the top of the list and opens it.
    func createNode() async {
        guard !isReadOnly, let space = selectedSpaceID else { return }
        do {
            let node = try await store(for: space).createNode(in: space, title: String(localized: "Untitled"), body: "")
            searchText = ""
            pendingSearch?.cancel()
            await reload()
            await openNode(node.id)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    /// The references of a note to notes of other spaces that lead somewhere on this Mac.
    func references(of node: Node.ID, in space: Space.ID) async -> [CrossReference] {
        (try? await mapStore(for: space)?.references(of: node, in: space)) ?? []
    }

    /// Opens the note of another space a reference of the open note leads to. Looked up again: it
    /// may be gone since the note was drawn, and then nothing opens.
    func openReference(_ target: CrossReference.Target) async {
        guard let from = editor?.nodeID, let space = editor?.spaceID,
              let found = await references(of: from, in: space).first(where: { $0.target == target }) else { return }
        await selectSpace(at: found.spaceURL)
        guard selectedSpace?.id == found.target.space else { return }
        await openNode(found.target.node)
    }

    /// Opens the note a `[[Title]]` link points to, if there is one.
    func openLinkedNode(titled title: String) async {
        if let target = CrossReference.target(of: title) {
            await openReference(target)
            return
        }
        guard let space = selectedSpaceID else { return }
        // `[[Transcript#00:12:03]]` opens the transcript at that moment of the audio.
        let (title, moment) = Moment.split(title)
        func open(_ id: Node.ID) async {
            requestedMoment = moment.map { RequestedMoment(node: id, milliseconds: $0) }
            await openNode(id)
        }
        do {
            let all = try await store(for: space).listNodes(in: space)
            if let exact = all.first(where: { $0.id == title }) {
                await open(exact.id)
                return
            }
            if let url = selectedSpace?.url, let from = editor?.nodeID,
               FileManager.default.fileExists(atPath: url.path(percentEncoded: false)) {
                struct Resolved: Decodable { var node_id: String? }
                let command = KnodeCommand(executable: Bundle.main.bundleURL.appending(path: "Contents/Helpers/knode"))
                let text = try await command.run(["onboard", "resolve-link", "--target", url.path(percentEncoded: false), "--from", from, "--reference", title])
                if let id = try JSONDecoder().decode(Resolved.self, from: Data(text.utf8)).node_id {
                    await open(id)
                    return
                }
            }
            // A project goes first, as the space resolves links.
            let named = all.filter { $0.title.caseInsensitiveCompare(title) == .orderedSame }
            if let match = named.first(where: { $0.kind == NodeKind.project }) ?? named.first {
                await open(match.id)
            }
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private func makeEditor(_ node: Node, in space: Space.ID) async -> NoteEditorModel {
        let editor = await NoteEditorModel.open(node, spaceID: space, store: store(for: space), saveDelay: saveDelay)
        editor.onSave = { [weak self] node in
            self?.didSave(node)
            Task { await self?.history?.load() }
        }
        return editor
    }

    // MARK: Deleting notes

    /// Whether notes of the selected space can be deleted: not those of the example space.
    var canDeleteNotes: Bool {
        guard !isReadOnly, let space = selectedSpaceID else { return false }
        return store(for: space) is any DeletedNotesStore
    }

    /// Asks the person to confirm deleting a note, the open one when `id` is nil.
    func askToDeleteNote(_ id: Node.ID? = nil) {
        guard canDeleteNotes, let id = id ?? editor?.nodeID else { return }
        noteToDelete = NoteDeletion(id: id, title: title(of: id))
    }

    /// Deletes a note as the person, after saving its unsaved edits. The delete is a change in
    /// the history of the space: `undoDeleteNote()` brings the note back with its links.
    func deleteNote(_ id: Node.ID) async {
        guard let space = selectedSpaceID, let deleter = store(for: space) as? any DeletedNotesStore else { return }
        let deletion = NoteDeletion(id: id, title: title(of: id))
        if editor?.nodeID == id { await openNode(nil) }
        do {
            try await deleter.deleteNode(id, in: space)
            guard space == selectedSpaceID else { return }
            lastDeletedNote = deletion
            toasts.show(String(localized: "“\(deletion.title)” is in Recently Deleted"), icon: .delete, seconds: 7,
                        action: KToastAction(title: String(localized: "Undo")) { [weak self] in
                            Task { await self?.undoDelete(of: deletion, in: space) }
                        })
            if let sync, let url = selectedSpace?.url {
                let links = await sync.links(showing: id, in: url)
                if !links.isEmpty { linksLeft = LinksLeft(note: deletion, links: links) }
            }
        } catch {
            errorMessage = error.localizedDescription
        }
        await reload()
        graph?.reloadSoon()
        await deletedNotes?.load()
    }

    /// Recently Deleted of a space, which is selected first.
    func recentlyDeleted(at url: URL) async -> RecentlyDeletedModel? {
        await selectSpace(at: url)
        guard let space = selectedSpace, space.url == url, let store = store(for: space.id) as? any DeletedNotesStore & SpaceStore else { return nil }
        let model = RecentlyDeletedModel(spaceID: space.id, store: store)
        model.onChange = { [weak self] in
            await self?.reload()
            self?.graph?.reloadSoon()
        }
        await model.load()
        return model
    }

    /// Undoes the last delete through the history and opens the note again.
    func undoDeleteNote() async {
        guard let deleted = lastDeletedNote, let space = selectedSpaceID else { return }
        await undoDelete(of: deleted, in: space)
    }

    /// Brings back one deleted note, also when others were deleted after it or another space is
    /// open now.
    private func undoDelete(of deleted: NoteDeletion, in space: Space.ID) async {
        let spaceStore = store(for: space)
        do {
            let changes = try await spaceStore.changes(of: deleted.id, in: space, limit: 1)
            if lastDeletedNote == deleted { lastDeletedNote = nil }
            guard let change = changes.first, change.action == ChangeRecord.Action.delete else { return }
            try await spaceStore.undo(change: change.id, in: space, force: false)
        } catch {
            errorMessage = error.localizedDescription
            return
        }
        guard space == selectedSpaceID else { return }
        await reload()
        graph?.reloadSoon()
        await openNode(deleted.id)
    }

    private func title(of id: Node.ID) -> String {
        let title = (nodes + projectNotes).first { $0.id == id }?.title ?? (editor?.nodeID == id ? editor?.title : nil) ?? ""
        return title.isEmpty ? String(localized: "Untitled") : title
    }

    // MARK: History

    func toggleHistory() {
        isShowingHistory.toggle()
    }

    /// Undoes the last change this person made to the open note, through its history: Edit >
    /// Undo Last Change. Returns false when there was nothing of theirs to undo.
    @discardableResult
    func undoLastChange() async -> Bool {
        guard !isReadOnly else { return false }
        return await history?.undoLastChange() ?? false
    }

    /// Redoes the change this person undid last in the open note: Edit > Redo Last Change.
    /// Returns false when there was nothing to redo.
    @discardableResult
    func redoLastChange() async -> Bool {
        guard !isReadOnly else { return false }
        return await history?.redoLastChange() ?? false
    }

    private func makeHistory() {
        guard let editor else {
            history = nil
            return
        }
        let history = NoteHistoryModel(nodeID: editor.nodeID, spaceID: editor.spaceID, store: store(for: editor.spaceID))
        history.currentTitle = { [weak editor] in editor?.title ?? "" }
        history.currentBody = { [weak editor] in editor?.body ?? "" }
        // Unsaved edits are saved first, so the history has them and an undo sees them.
        history.willChange = { [weak editor] in await editor?.save() }
        history.didChange = { [weak self] in await self?.reloadEditor() }
        if let sync, let url = knownSpaceURL(editor.spaceID) {
            history.signers = { changes in
                guard sync.server(for: url) != nil else { return [] }
                return (try? await sync.client.authors(of: changes, in: url)) ?? []
            }
        }
        history.spaceURL = { [weak self] id in self?.knownSpaceURL(id) }
        history.didUndoMove = { [weak self] in
            await self?.openNode(nil)
            await self?.reload()
        }
        self.history = history
        if isShowingHistory { Task { await history.load() } }
    }

    /// Reads the open note again after its history changed it, and the list with it.
    private func reloadEditor() async {
        guard let editor else { return }
        do {
            let node = try await store(for: editor.spaceID).node(editor.nodeID, in: editor.spaceID)
            guard self.editor === editor else { return }
            // A new editor comes with a new history, loaded when the panel shows.
            let reopened = await makeEditor(node, in: editor.spaceID)
            guard self.editor === editor else { return }
            self.editor = reopened
            await reload()
        } catch SpaceStoreError.nodeNotFound {
            if self.editor === editor { self.editor = nil }
            await reload()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    // MARK: Map

    /// The map side of a space's store, when it has one.
    private func mapStore(for space: Space.ID) -> (any MapStore)? {
        store(for: space) as? any MapStore
    }

    /// Whether the selected space can show a graph and canvases.
    var hasMap: Bool {
        selectedSpaceID.map { mapStore(for: $0) != nil } ?? false
    }

    func toggleGraph() {
        mode = mode == .graph ? .notes : .graph
    }

    private func modeDidChange() {
        guard mode == .graph, let space = selectedSpaceID, let store = mapStore(for: space) else { return }
        if graph == nil || graph?.spaceID != space {
            let graph = GraphModel(spaceID: space, store: store)
            graph.isReadOnly = { [weak self] in self?.isReadOnly ?? false }
            graph.onOpen = { [weak self] id in
                guard let self else { return }
                Task {
                    self.mode = .notes
                    await self.openNode(id)
                }
            }
            self.graph = graph
            Task { await graph.load() }
        } else {
            Task { await graph?.reload() }
        }
    }

    /// Creates an empty canvas and opens it.
    func createCanvas() async {
        guard !isReadOnly, let space = selectedSpaceID, let store = mapStore(for: space) else { return }
        do {
            let view = try await store.createCanvas(title: String(localized: "Untitled Canvas"), in: space)
            searchText = ""
            pendingSearch?.cancel()
            mode = .notes
            await reload()
            await openNode(view.nodeID)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private func makeCanvas(for node: Node, in space: Space.ID) -> CanvasModel? {
        guard node.kind == NodeKind.canvas, let store = mapStore(for: space) else { return nil }
        let canvas = CanvasModel(spaceID: space, nodeID: node.id, store: store)
        canvas.isReadOnly = { [weak self] in self?.isReadOnly ?? false }
        canvas.onOpen = { [weak self] id in Task { await self?.openNode(id) } }
        Task { await canvas.load() }
        return canvas
    }

    private func makeLinks() {
        guard let editor, let store = mapStore(for: editor.spaceID) else {
            links = nil
            return
        }
        let links = NoteLinksModel(spaceID: editor.spaceID, nodeID: editor.nodeID, store: store)
        links.isReadOnly = { [weak self] in self?.isReadOnly ?? false }
        links.didChange = { [weak self] in
            self?.graph?.reloadSoon()
            await self?.canvas?.load()
        }
        self.links = links
        if isShowingLinks { Task { await links.load() } }
    }

    func toggleLinks() {
        isShowingLinks.toggle()
    }

    struct RequestedMoment: Equatable {
        var node: Node.ID
        var milliseconds: Int
    }

    /// The moment of its audio a link asked a note for, until its player takes it.
    var requestedMoment: RequestedMoment?

    // MARK: Attachments

    /// Brings to this Mac a file that came to its space by its name only: sync leaves the files on
    /// the server until something here needs them.
    func bringFile(_ file: SyncedFile) async -> SyncedFile.Arrival {
        // Asked now: at launch the app does not know yet what syncs.
        guard let sync, let status = try? await sync.client.status() else { return .notYet }
        guard status.spaces.contains(where: { SyncModel.same($0.space, file.spaceURL) }) else { return .neverHere }
        guard let store = store(for: file.space) as? any AttachmentStore,
              let found = try? await store.attachments(of: file.node, in: file.space) else { return .notYet }
        guard let attachment = found.first(where: { $0.name == file.name }) else { return .neverHere }
        return (try? await sync.client.fetch(attachment.hash, in: file.spaceURL)) == true ? .here : .notYet
    }

    private func makeAttachments() {
        guard let editor, let store = store(for: editor.spaceID) as? any AttachmentStore else {
            attachments = nil
            return
        }
        let attachments = NoteAttachmentsModel(spaceID: editor.spaceID, nodeID: editor.nodeID, store: store)
        attachments.isReadOnly = { [weak self] in self?.isReadOnly ?? false }
        if let sync, let url = knownSpaceURL(editor.spaceID), sync.entry(for: url) != nil {
            attachments.fetch = { hash in (try? await sync.client.fetch(hash, in: url)) ?? false }
        }
        self.attachments = attachments
        // The preview shows the attached images and PDFs where the body names them.
        Task { await attachments.load() }
    }

    /// Whether files can be attached to the open note: not in the example space.
    var canAttach: Bool { attachments != nil && !isReadOnly }

    /// Attaches files to the open note and returns the names to show them by, those the body
    /// does not show yet. Files dropped in the text go where they were dropped; elsewhere, use
    /// `attachFilesAtEnd`.
    func attachFiles(_ urls: [URL]) async -> [String] {
        guard let editor, let attachments, attachments.nodeID == editor.nodeID else { return [] }
        let added = await attachments.attachFiles(urls)
        return newEmbeds(added, in: editor)
    }

    /// Attaches a pasted image to the open note and returns the name to show it by, or nil.
    func attachPastedImage(_ data: Data, named name: String) async -> String? {
        guard let editor, let attachments, attachments.nodeID == editor.nodeID,
              let added = await attachments.attach(data, named: name)
        else { return nil }
        return added.name
    }

    /// Attaches files to the open note and shows each at the end of its body.
    func attachFilesAtEnd(_ urls: [URL]) async {
        guard let editor else { return }
        let names = await attachFiles(urls)
        guard self.editor === editor, !names.isEmpty else { return }
        editor.body = NoteAttachmentsModel.body(editor.body, embedding: names)
    }

    private func newEmbeds(_ added: [AttachmentInfo], in editor: NoteEditorModel) -> [String] {
        var names: [String] = []
        for attachment in added where !names.contains(attachment.name) && !editor.body.contains(attachment.embed) {
            names.append(attachment.name)
        }
        return names
    }

    /// Opens the file an attachment of the open note is, for a `[[name]]` link in its preview.
    /// Returns false when the note has no attachment of that name.
    func openAttachment(named name: String) -> Bool {
        guard let attachments, let attachment = attachments.attachment(named: name) else { return false }
        attachments.open(attachment)
        return true
    }

    /// Whether files dropped on a canvas can be attached: not in the example space.
    func canAttachFiles(to canvas: CanvasModel) -> Bool {
        store(for: canvas.spaceID) is any AttachmentStore
    }

    /// Puts files dropped on a canvas on it: a note for each, named after the file, with the file
    /// attached and shown in its body.
    func addFiles(_ urls: [URL], to canvas: CanvasModel, at point: CGPoint) async {
        let space = canvas.spaceID
        guard let store = store(for: space) as? any AttachmentStore else { return }
        let (files, refused) = NoteAttachmentsModel.attachable(urls)
        var notes: [NodeSummary] = []
        for url in files {
            do {
                let name = url.lastPathComponent
                let node = try await self.store(for: space).createNode(in: space, title: name, body: AttachmentInfo.embed(name) + "\n")
                let attached = try await store.attachFile(at: url, to: node.id, in: space)
                var shown = node
                if attached.name != name {
                    shown = try await self.store(for: space).updateNode(node.id, in: space, title: nil, body: attached.embed + "\n")
                }
                notes.append(shown.summary)
            } catch {
                errorMessage = String(localized: "\(url.lastPathComponent) could not be added: \(error.localizedDescription)")
            }
        }
        if let message = refused.first { errorMessage = message }
        guard !notes.isEmpty else { return }
        await canvas.add(notes, at: point)
        await reload()
    }

    // MARK: Changes made by others

    /// Shows a change someone else made, such as an agent writing through Knode Service: the list
    /// reloads, and the open note too when it changed and has no unsaved edits. A space renamed or
    /// given another icon shows its new name and icon.
    func apply(_ change: SpaceChange) async {
        switch change.kind {
        case .renamed, .settings:
            await refreshSpace(change.space)
            return
        case .folders:
            // The Folders and Capture screen follows its space itself.
            return
        case .linkKinds, .views:
            // Only the map shows these: its graph, the open canvas and the links panel.
            guard change.space == selectedSpaceID else { return }
            graph?.reloadSoon()
            if change.kind == .views, let graph { Task { await graph.reloadViews() } }
            if let links { Task { await links.load() } }
            if let canvas { Task { await canvas.load() } }
            return
        case .activity:
            // Nothing changed: the graph shows what the agent is reading.
            guard change.space == selectedSpaceID, let agent = change.author?.name else { return }
            graph?.agentRead(change.nodes, by: agent)
            return
        case .reload:
            await refreshSpace(change.space)
        case .create, .update, .delete, .link, .unlink:
            break
        }
        guard change.space == selectedSpaceID else { return }
        scheduleReload()
        graph?.reloadSoon()
        if let links, change.kind == .reload || change.nodeID == links.nodeID || change.kind == .link || change.kind == .unlink {
            Task { await links.load() }
        }
        if let attachments, change.kind == .reload || change.nodeID == attachments.nodeID && change.kind == .update {
            // Attaching or removing a file sends `update` for the note.
            Task { await attachments.load() }
        }
        if let canvas, change.kind != .update || change.nodeID == canvas.nodeID {
            Task { await canvas.load() }
        }
        guard let editor, change.nodeID == editor.nodeID || change.kind == .reload else { return }
        if editor.isShared, change.kind == .update || change.kind == .reload {
            // Edited together: the open text follows, without losing what the person types.
            editor.remoteChanged(version: change.version, author: change.author)
            if change.version == nil, let node = try? await store(for: change.space).node(editor.nodeID, in: change.space) {
                editor.remoteTitle(node.title)
            }
            return
        }
        if let author = change.author { editor.remoteChanged(version: nil, author: author) }
        do {
            let node = try await store(for: change.space).node(editor.nodeID, in: change.space)
            // The app's own saves come back as changes too: those are already shown.
            guard self.editor === editor, !editor.hasUnsavedChanges, node.updatedAt > editor.updatedAt else { return }
            let reopened = await makeEditor(node, in: change.space)
            guard self.editor === editor, !editor.hasUnsavedChanges else { return }
            self.editor = reopened
        } catch SpaceStoreError.nodeNotFound {
            if self.editor === editor { self.editor = nil }
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    /// Reads the name and icon of an open space again, after someone changed them.
    func refreshSpace(_ id: Space.ID) async {
        guard spaces.contains(where: { $0.id == id }), !exampleSpaceIDs.contains(id),
              let space = try? await store.spaceDetails(id)
        else { return }
        update(id) { open in
            open.name = space.name
            open.icon = space.icon
        }
    }

    /// The storage view of a space, opening the space if needed. Show opens a file's node here.
    func storageModel(at url: URL) async -> SpaceStorageModel? {
        do {
            let space = try await openedSpace(at: url)
            let store = store(for: space.id)
            guard let storage = store as? any SpaceStorage else { return nil }
            return SpaceStorageModel(space: space.id, storage: storage, attachments: store as? any AttachmentStore, media: store as? any SpaceMediaStore,
                                     cloud: { [weak self] in await self?.sync?.cloudStorage(of: url) }) { [weak self] node in
                await self?.selectSpace(at: url)
                await self?.openNode(node)
            }
        } catch {
            errorMessage = error.localizedDescription
            return nil
        }
    }

    /// The Folders and Capture screen of a space, opening the space if needed.
    func foldersModel(at url: URL) async -> SpaceFoldersModel? {
        do {
            let space = try await openedSpace(at: url)
            let folders = SpaceFoldersModel(space: space, store: store(for: space.id))
            folders.spaceURL = url
            folders.isShared = sync?.server(for: url) != nil
            folders.captureSpaces = { [settings] in settings.captureSpaces() }
            folders.projectsChanged = { [weak self] in
                if self?.selectedSpaceID == space.id { await self?.reload() }
            }
            return folders
        } catch {
            errorMessage = error.localizedDescription
            return nil
        }
    }

    /// Reloads the list once for a burst of changes.
    private func scheduleReload() {
        guard pendingReload == nil else { return }
        pendingReload = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(100))
            self?.pendingReload = nil
            await self?.reload()
            await self?.deletedNotes?.load()
        }
    }

    private func didSave(_ node: Node) {
        // Keep the list in step without a reload: move the note to the top, as it is now the newest.
        guard searchText.isEmpty else {
            // A result keeps its snippet: only the title and the time change.
            if let index = nodes.firstIndex(where: { $0.id == node.id }) {
                nodes[index].title = node.title
                nodes[index].updatedAt = node.updatedAt
            }
            if let index = searchResults?.hits.firstIndex(where: { $0.id == node.id }) {
                searchResults?.hits[index].summary.title = node.title
                searchResults?.hits[index].summary.updatedAt = node.updatedAt
            }
            return
        }
        nodes.removeAll { $0.id == node.id }
        nodes.insert(node.summary, at: 0)
    }
}

/// What the sidebar of a space lists: its projects, or its most recent notes.
enum SidebarListMode: Hashable {
    case projects, recent
}

extension AppModel {
    /// The text of a node, for a project's page; empty when it cannot be read.
    func body(of id: Node.ID) async -> String {
        guard let space = selectedSpaceID else { return "" }
        return (try? await store(for: space).node(id, in: space).body) ?? ""
    }
}

/// The links of this Mac that still show a note that was deleted.
struct LinksLeft: Identifiable, Hashable {
    var note: NoteDeletion
    var links: [SharedNote]
    var id: Node.ID { note.id }
}

/// A note to delete, or deleted last: its id and its title when it was deleted.
struct NoteDeletion: Identifiable, Hashable {
    var id: Node.ID
    var title: String
}
