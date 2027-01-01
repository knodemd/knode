import AppKit
import KnodeBrand
import SwiftUI

@main
struct KnodeApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate
    // Spaces are read and written through Knode Service when it runs, else by the Rust core in the
    // app (core/crates/knode-ffi); only the example space lives in memory.
    @State private var model: AppModel
    @State private var service: ServiceMonitor
    @State private var agents: AgentsModel
    @State private var searchIndex: SearchIndexModel
    @State private var sources: SourcesModel
    /// The sources Connect your things shows, in the main window: apart from Settings', which
    /// may show another space at the same time.
    @State private var connectSources: SourcesModel
    @State private var recording: RecordingController
    @State private var recordings: RecordingsProcessor
    @State private var speechModels: SpeechModelStore
    @State private var languages: (own: [Locale], others: [Locale]) = ([], [])
    /// Runs the calendar source for the spaces it is connected to, for the life of the app.
    @MainActor private static var calendarSyncer: CalendarSyncer?
    /// Runs the Photos library source for the spaces it is connected to, for the life of the app.
    @MainActor private static var photosLibrarySyncer: PhotosLibrarySyncer?
    @State private var photos: PhotosProcessor
    @State private var media: MediaImporter
    @State private var dockIndicator: RecordingDockIndicator

    init() {
        // While tests run in the app, the list of spaces stays in memory and Knode's home is another one.
        let testing = ProcessInfo.processInfo.environment.keys.contains { $0.hasPrefix("XCTest") }
        if testing { KnodeHome.leaveThePersonsOwn() }
        KFont.register()
        let store = RoutingSpaceStore()
        let command: @MainActor () -> KnodeCommand = { KnodeCommand(executable: CommandLineTool.forThisApp.executable()) }
        let service = ServiceMonitor(command: command)
        let model = AppModel(
            store: store,
            recentSpaces: RecentSpaces(),
            library: testing ? nil : SpaceLibrary(),
            settings: CoreKnodeSettings(),
            preferences: testing ? nil : .standard
        )
        _model = State(initialValue: model)
        // Sync is done by Knode Service; the app shows it and mirrors its folder in iCloud.
        let sync = SyncModel(cloud: .live(), preferences: testing ? nil : .standard)
        sync.spacesFolder = { [model] in model.settings.spacesFolder }
        sync.didBring = { [weak model] url in
            guard let model else { return }
            try? model.settings.rememberSpace(url)
            model.refreshKnownSpaces()
        }
        model.sync = sync
        model.devices = DevicesModel(sync: sync)
        if !testing { sync.start() }
        if !testing { BrowserSignIn.takeOver() }
        // Apple's recognition writes recordings, with nothing to download. These are the small models that
        // tell voices apart and the large ones that make fewer mistakes, each for who wants it.
        let speechModels = SpeechModelStore(
            folder: KnodeHome.current.speechModels,
            voices: SpeechModelStore(model: .voices, folder: KnodeHome.current.speechModels)
        )
        _speechModels = State(initialValue: speechModels)
        // The one pipeline that transcribes and summarises recordings on this Mac: the meetings
        // recorded here and those that connectors bring in, such as voice memos.
        let recordings = RecordingsProcessor(
            store: store,
            transcriber: DeviceTranscriber(models: { await speechModels.ready() }, voices: { await speechModels.voices?.ready() }),
            summarizer: FoundationModelsSummarizer(),
            spaceURLs: { [model] in model.recordingSpaceURLs },
            bring: { [model] in await model.bringFile($0) }
        )
        _recordings = State(initialValue: recordings)
        // Photos are read, and audio and video added by hand transcribed, on this Mac too.
        let photos = PhotosProcessor(store: store, reader: VisionPhotoReader(), spaceURLs: { [model] in model.recordingSpaceURLs },
                                     bring: { [model] in await model.bringFile($0) })
        _photos = State(initialValue: photos)
        _media = State(initialValue: MediaImporter(store: store) { url, kind in
            if kind == .photo { photos.scan(spaceAt: url) } else { recordings.scan(spaceAt: url) }
        })
        let recording = RecordingController(
            recorder: MeetingRecorder(),
            sink: StoreRecordingSink(store: store, calendar: ServiceCalendarClient()),
            processor: recordings,
            consent: DefaultsRecordingConsentStore(),
            unsaved: UnsavedRecordingStore(home: .current)
        )
        _recording = State(initialValue: recording)
        // A Dock badge for as long as it records: the menu bar item can be hidden by a full menu bar.
        _dockIndicator = State(initialValue: RecordingDockIndicator(controller: recording, dock: AppDockBadge()))
        service.onRunningChange = { running in
            if running {
                Task {
                    await store.serviceDidStart()
                    recordings.serviceDidStart()
                    photos.serviceDidStart()
                    if !testing { await recording.saveUnsaved() }
                }
            }
        }
        service.start()
        if !testing {
            recordings.start()
            photos.start()
            // Recordings that could not be saved before, such as when the app quit while saving.
            Task { await recording.saveUnsaved() }
            Task.detached(priority: .utility) { SpeechDraft.clean() }
        }
        // Quitting while a meeting records stops it, closes its files and saves it first.
        // A transcription under way stops where it is and goes on at the next launch: whisper.cpp
        // ends the app with a crash when it goes while a model is loaded.
        AppDelegate.beforeTerminating = { [recording, recordings] in
            if recording.shouldDelayTermination { await recording.prepareForTermination(timeout: .seconds(20)) }
            let stopping = Task { await recordings.stop() }
            let limit = Task { try? await Task.sleep(for: .seconds(8)) }
            Task { await stopping.value; limit.cancel() }
            await limit.value
            return true
        }
        _service = State(initialValue: service)
        _agents = State(initialValue: AgentsModel(directory: ServiceAgentDirectory(), command: command, startService: { await service.startService() }))
        // The calendar is read here, through EventKit, and handed to Knode Service, which lists it
        // as a source and writes its events. Access is asked for only when it is connected.
        let calendarStore = EventKitCalendarStore()
        let calendarClient = ServiceCalendarClient()
        // The Photos library is read here, through PhotoKit, and handed to Knode Service, which
        // lists it as a source and writes its photos and videos. Access is asked for only when it
        // is connected.
        let photoLibrary = PhotoKitLibrary()
        let photosLibraryClient = ServicePhotosLibraryClient()
        let sourcesClient = ServiceSourcesClient()
        if !testing {
            let syncer = CalendarSyncer(store: calendarStore, client: calendarClient)
            Self.calendarSyncer = syncer
            Task { await syncer.start() }
            let photosSyncer = PhotosLibrarySyncer(library: photoLibrary, client: photosLibraryClient)
            Self.photosLibrarySyncer = photosSyncer
            Task { await photosSyncer.start() }
        }
        let signIns = SourceSignIns(
            [
                CalendarWire.source: CalendarAccessSignIn(store: calendarStore, client: calendarClient, openURL: { url in
                    Task { @MainActor in NSWorkspace.shared.open(url) }
                }),
                PhotosLibraryWire.source: PhotosLibraryAccessSignIn(library: photoLibrary, client: photosLibraryClient, openURL: { url in
                    Task { @MainActor in NSWorkspace.shared.open(url) }
                }),
            ],
            fallback: ServiceSourceSignIn(client: sourcesClient)
        )
        let accessCheck = SourceAccessCheck.live(client: sourcesClient, restartService: { await service.restartService() })
        let makeSources = {
            SourcesModel(
                client: sourcesClient,
                signIns: signIns,
                openURL: { NSWorkspace.shared.open($0) },
                startService: { await service.startService() },
                contacts: testing ? NoContactStore() : SystemContactStore(),
                preferences: testing ? nil : .standard,
                accessCheck: accessCheck
            )
        }
        _sources = State(initialValue: makeSources())
        _connectSources = State(initialValue: makeSources())
        _searchIndex = State(initialValue: SearchIndexModel(service: ServiceSearchIndex(), settings: CoreKnodeSettings(), startService: { await service.startService() }))
    }

    var body: some Scene {
        Window("Knode", id: "main") {
            ContentView()
                .knodeTheme(background: true)
                .environment(model)
                .environment(agents)
                .environment(media)
                .environment(recording)
                .environment(connectSources)
                .task { languages = await DeviceTranscriber.languages() }
                .task {
                    // Once the knode command is installed on the first run: Connect your AIs,
                    // unless Get started is open, which shows the same step.
                    appDelegate.installer.whenReadyOnFirstRun { [model] in model.showConnectAgents() }
                }
                .onOpenURL { url in
                    if url.scheme?.lowercased() == "knode" {
                        if let link = OpenInviteModel.link(in: url.absoluteString) {
                            model.openInvitation(link)
                        } else {
                            BrowserSignIn.comeBack(with: url)
                        }
                    } else if !model.incoming.take(url) { Task { await model.openSpace(at: url) } }
                }
                // Back from the terminal or an agent: list the spaces made meanwhile.
                .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
                    model.refreshKnownSpaces()
                }
                .task {
                    guard model.spaces.isEmpty else { return }
                    // `-KnodeOpenSpace <path>` opens a space at launch; `-KnodeOpenExample YES`
                    // opens the example space. Either way the newest note opens too.
                    if let path = UserDefaults.standard.string(forKey: "KnodeOpenSpace") {
                        await model.openSpace(at: URL(filePath: path, directoryHint: .isDirectory))
                        await model.openNode(model.nodes.first?.id)
                    } else if UserDefaults.standard.bool(forKey: "KnodeOpenExample") {
                        await model.openExampleSpace()
                        await model.openNode(model.nodes.first?.id)
                    }
                }
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 1200, height: 760)
        .commands {
            SpaceCommands(model: model, media: media)
            RecordingCommands(controller: recording, model: model, processor: recordings, languages: languages)
            #if DEBUG
            DesignGalleryCommands()
            #endif
            CommandGroup(after: .appInfo) {
                Button("Install Command Line Tool…") { Task { await appDelegate.installer.install() } }
                Button("Uninstall Command Line Tool…") { Task { await appDelegate.installer.uninstall() } }
                Button("Connect Your AIs…") { model.showConnectAgents() }
                    .disabled(!model.canShowConnectAgents)
                Button("Connect Your Things…") { model.showConnectSources() }
                    .disabled(!model.canShowConnectSources)
            }
        }

        Settings {
            SettingsView()
                .environment(model)
                .environment(agents)
                .environment(searchIndex)
                .environment(sources)
                .environment(service)
                .environment(recordings)
                .environment(speechModels)
        }
        .windowResizability(.contentSize)

        Window("Record Meeting", id: RecordingWindow.id) {
            RecordingWindow()
                .knodeTheme(background: true)
                .environment(recording)
                .environment(model)
        }
        .windowResizability(.contentSize)

        #if DEBUG
        Window("Design Gallery", id: DesignGallery.windowID) {
            DesignGallery()
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 1040, height: 820)
        #endif

        MenuBarExtra {
            ServiceMenu(monitor: service, model: model, searchIndex: searchIndex, recording: recording, recordings: recordings)
                .environment(photos)
        } label: {
            if recording.isRecording {
                // Always visible while recording: a dot and the time, beside the icon.
                Image(systemName: recording.isPaused ? "pause.circle.fill" : "record.circle.fill")
                    .accessibilityLabel(recording.isPaused ? String(localized: "Recording paused") : String(localized: "Recording"))
                Text(RecordingText.elapsed(recording.elapsedSeconds))
            } else {
                KnodeMenuBarIcon.image(paused: !service.isRunning)
                    .accessibilityLabel(service.isRunning ? String(localized: "Knode Service, running") : String(localized: "Knode Service, stopped"))
            }
        }
        .menuBarExtraStyle(.window)
    }
}

/// Keeps the app in the menu bar when its window closes, offers to move it to Applications when it
/// runs from elsewhere, and offers to install the `knode` command or point it at this copy.
@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    let installer = CommandLineToolInstaller()
    let mover = ApplicationMover()

    func applicationWillFinishLaunching(_ notification: Notification) {
        // Before any window shows, and not in `KnodeApp.init`, where there is no application yet.
        KAppearance.current().apply()
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        // Never while tests run in the app: the sheet would wait for a click.
        guard !ProcessInfo.processInfo.environment.keys.contains(where: { $0.hasPrefix("XCTest") }) else { return }
        // Opening the app again, as from the Dock, brings its main window back.
        KPrompts.shared.openWindow = { NSWorkspace.shared.open(Bundle.main.bundleURL) }
        Task { [installer, mover] in
            #if !DEBUG
            // Debug builds run from Xcode's build folder on purpose.
            if await mover.offerToMove() { return }
            #endif
            await installer.offerOnLaunch()
        }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        false
    }

    /// Work to finish before the app quits; returns false when there is none. Set by `KnodeApp`.
    static var beforeTerminating: (@MainActor () async -> Bool)?

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard let work = Self.beforeTerminating else { return .terminateNow }
        Task { @MainActor in
            _ = await work()
            sender.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }
}

/// The Record menu: the same recordings as the menu bar item, which macOS hides when the menu
/// bar is full.
struct RecordingCommands: Commands {
    let controller: RecordingController
    let model: AppModel
    let processor: RecordingsProcessor
    /// The languages to choose from: the person's own, then the others.
    var languages: (own: [Locale], others: [Locale]) = ([], [])
    @Environment(\.openWindow) private var openWindow

    var body: some Commands {
        let state = controller.commandState
        CommandMenu("Record") {
            Button(state.primaryTitle) {
                if state.isRecording {
                    controller.stop()
                    RecordingWindow.show(openWindow)
                } else {
                    begin(.online(.allApps))
                }
            }
            .keyboardShortcut(.record)
            .disabled(!state.canStart && !state.canStop)

            Button("Record In Person…") { begin(.inPerson) }
                .keyboardShortcut(.recordInPerson)
                .disabled(!state.canStart)

            Divider()

            Button(state.pauseTitle) {
                state.isPaused ? controller.resume() : controller.pause()
            }
            .keyboardShortcut(.pauseRecording)
            .disabled(!state.canPauseOrResume)

            Button("Show Recording") { RecordingWindow.show(openWindow) }
                .disabled(controller.phase == .idle)

            Divider()

            // The open recording, such as one transcribed in the wrong language.
            Button("Transcribe Again") {
                guard let editor = model.editor else { return }
                Task {
                    do { try await processor.transcribeAgain(editor.nodeID, in: editor.spaceID) } catch { NSSound.beep() }
                }
            }
            .disabled(!Self.isRecording(model.editor?.kind))
            Menu("Transcribe Again In") {
                ForEach(languages.own, id: \.identifier, content: transcribeButton)
                Divider()
                ForEach(languages.others, id: \.identifier, content: transcribeButton)
            }
            .disabled(!Self.isRecording(model.editor?.kind))

            Button(processor.isPaused ? String(localized: "Resume Transcribing") : String(localized: "Pause Transcribing")) {
                processor.isPaused ? processor.resume() : processor.pause()
            }
        }
    }

    private func transcribeButton(_ language: Locale) -> some View {
        Button(DeviceTranscriber.name(of: language)) {
            guard let editor = model.editor else { return }
            Task {
                do { try await processor.transcribeAgain(editor.nodeID, in: editor.spaceID, language: language) } catch { NSSound.beep() }
            }
        }
    }

    /// Whether a note of this kind is a recording the app transcribes.
    static func isRecording(_ kind: String?) -> Bool {
        kind.flatMap(StoredRecording.Kind.init(rawValue:)) != nil
    }

    private func begin(_ mode: RecordingMode) {
        controller.begin(mode)
        RecordingWindow.show(openWindow)
    }
}

struct SpaceCommands: Commands {
    let model: AppModel
    let media: MediaImporter
    @AppStorage("sidebarCollapsed") private var sidebarCollapsed = false
    @AppStorage(NoteText.sizeKey) private var textSize = NoteText.standard
    @Environment(\.openWindow) private var openWindow

    var body: some Commands {
        CommandGroup(replacing: .newItem) {
            Button("New Note") {
                Task { await model.createNode() }
            }
            .keyboardShortcut(.newNote)
            .disabled(model.selectedSpaceID == nil || model.isReadOnly)

            Button("New Canvas") {
                Task { await model.createCanvas() }
            }
            .keyboardShortcut(.newCanvas)
            .disabled(!model.hasMap || model.isReadOnly)

            Button("New Space…") {
                model.sheet = .newSpace
            }
            .keyboardShortcut(.newSpace)

            Button("Open Invitation…") { model.openInvitation("") }
                .disabled(model.sync == nil)

            Divider()
            MediaMenuItems(model: model, media: media)
            Divider()

            Button("Open Space…") {
                if let url = SpacePanels.chooseSpace() { Task { await model.openSpace(at: url) } }
            }
            .keyboardShortcut(.openSpace)

            Menu("Open Recent") {
                ForEach(model.recentSpaceURLs, id: \.self) { url in
                    Button(url.deletingPathExtension().lastPathComponent) {
                        Task { await model.openSpace(at: url) }
                    }
                }
                Divider()
                Button("Clear Menu") { model.clearRecentSpaces() }
                    .disabled(model.recentSpaceURLs.isEmpty)
            }
        }

        CommandMenu("Space") {
            let items = model.sidebarSpaces
            ForEach(Array(items.prefix(9).enumerated()), id: \.element.id) { index, item in
                Button {
                    Task { await model.selectSpace(number: index + 1) }
                } label: {
                    Text(item.icon.map { "\($0) \(item.name)" } ?? item.name)
                }
                .keyboardShortcut(KeyEquivalent(Character(String(index + 1))), modifiers: .command)
            }
            if !items.isEmpty { Divider() }
            if let selected = items.first(where: { $0.url == model.selectedSpaceURL }) {
                SpaceMenuItems(item: selected)
                    .environment(model)
            } else {
                Text("No Space Selected")
            }
        }

        // Command-Z and Shift-Command-Z stay the text's own undo while typing. These undo and redo
        // whole saved changes of the note, through its history, so they also reach changes made
        // before the note was opened, from this app or the knode command.
        CommandGroup(after: .undoRedo) {
            Button("Undo Last Change to Note") {
                Task { if await !model.undoLastChange() { NSSound.beep() } }
            }
            .keyboardShortcut(.undoChange)
            .disabled(model.editor == nil || model.isReadOnly)

            Button("Redo Last Change to Note") {
                Task { if await !model.redoLastChange() { NSSound.beep() } }
            }
            .keyboardShortcut(.redoChange)
            .disabled(model.editor == nil || model.isReadOnly)

            Button(model.lastDeletedNote.map { String(localized: "Undo Delete of “\($0.title)”") } ?? String(localized: "Undo Delete Note")) {
                Task { await model.undoDeleteNote() }
            }
            .disabled(model.lastDeletedNote == nil)
        }

        // Command-Delete deletes a note from the list, where it asks first; in the note's text it
        // stays the text's own, so the menu item has no shortcut of its own.
        CommandGroup(after: .pasteboard) {
            Button("Delete Note…") { model.askToDeleteNote() }
                .disabled(model.editor == nil || !model.canDeleteNotes)
        }

        CommandGroup(after: .sidebar) {
            Button("Search Everything…") {
                // From another window, or with none, the main one comes first.
                openWindow(id: "main")
                model.togglePalette()
            }
                .keyboardShortcut(.palette)
            Button(sidebarCollapsed ? String(localized: "Show Sidebar") : String(localized: "Hide Sidebar")) { sidebarCollapsed.toggle() }
                .keyboardShortcut(.sidebar)
            Divider()

            Button("Go to Home") { Task { await model.goHome() } }
                .keyboardShortcut(.home)
                .disabled(model.selectedSpaceID == nil)

            Button(model.mode == .graph ? String(localized: "Show Notes") : String(localized: "Show Graph")) {
                model.toggleGraph()
            }
            .keyboardShortcut(.graph)
            .disabled(!model.hasMap)

            Button(model.isShowingLinks ? String(localized: "Hide Links") : String(localized: "Show Links")) {
                model.toggleLinks()
            }
            .keyboardShortcut(.links)
            .disabled(model.editor == nil || model.links == nil)

            Button(model.isShowingAttachments ? String(localized: "Hide Attachments") : String(localized: "Show Attachments")) {
                model.isShowingAttachments.toggle()
            }
            .keyboardShortcut(.attachments)
            .disabled(model.editor == nil || !model.canAttach)

            Button(model.isShowingHistory ? String(localized: "Hide History") : String(localized: "Show History")) {
                model.toggleHistory()
            }
            .keyboardShortcut(.history)
            .disabled(model.editor == nil)

            Divider()
            Button("Bigger Text") { textSize = NoteText.step(from: textSize, by: 1) }
                .keyboardShortcut(.biggerText)
                .disabled(textSize >= NoteText.sizes[NoteText.sizes.count - 1])
            Button("Smaller Text") { textSize = NoteText.step(from: textSize, by: -1) }
                .keyboardShortcut(.smallerText)
                .disabled(textSize <= NoteText.sizes[0])
        }
    }
}
