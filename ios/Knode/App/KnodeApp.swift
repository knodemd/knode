import KnodeCore
import SwiftUI

@main
struct KnodeApp: App {
    @State private var launch = Launch()
    @Environment(\.scenePhase) private var phase

    init() {
        Appearance.apply()
        let launch = launch
        BackgroundIndexing.register {
            await launch.start()
            await launch.model?.indexInBackground()
        } stop: { launch.model?.stopIndexing() }
        // iOS starts the app when a recording of the watch comes, without a window.
        launch.watch.arrived = {
            await launch.start()
            await launch.model?.takeFromWatch()
        }
        launch.watch.outOfTime = { await launch.model?.outOfTimeForWatch() }
        launch.watch.asked = { await launch.model?.tellWatch() }
        launch.watch.listen()
    }

    var body: some Scene {
        WindowGroup {
            Group {
                    if let model = launch.model {
                        RootView().environment(model)
                    } else if let message = launch.error {
                        ContentUnavailableView {
                            KLabel("Knode can't open", glyph: .warning, points: 42)
                        } description: { Text(message) } actions: {
                            Button("Try Again") { Task { await launch.start() } }
                        }
                    } else {
                        Color.kBackground.ignoresSafeArea()
                    }
                }
                .knodeStyle()
                .task { await launch.start() }
                .onOpenURL { launch.open($0) }
            }
            .onChange(of: phase) { _, phase in
                guard let model = launch.model else { return }
                switch phase {
                case .background: model.enterBackground()
                case .active: Task { await model.becomeActive() }
                default: break
                }
            }
            .backgroundTask(.appRefresh(BackgroundSync.id)) {
                await launch.start()
                await launch.model?.syncInBackground()
            }
            .backgroundTask(.urlSession(ModelFetcher.id)) {
                await launch.start()
                await launch.model?.meaning.finishDownloadInBackground()
            }
            .commands { KnodeCommands(model: launch.model) }
        }
    }
    
    /// Opens the library when the app starts.
    @MainActor
    @Observable
    final class Launch {
        var model: AppModel?
        var error: String?
        let watch = WatchReceiver()
        /// The link that started the app, opened once the library is.
        @ObservationIgnored private var link: URL?
    
        func open(_ url: URL) {
            guard let model else { link = url; return }
            Task { await model.open(url) }
        }
    
        /// Copies made for the app that nothing uses any more, of files deleted since among them.
        private static func removeCopies() {
            for name in ["Picked", "Attachments"] {
                try? FileManager.default.removeItem(at: .temporaryDirectory.appending(path: name, directoryHint: .isDirectory))
            }
        }
    
        @ObservationIgnored private var starting = false
    
        func start() async {
            // The window and a background task may both ask.
            guard model == nil, !starting else { return }
            starting = true
            defer { starting = false }
            error = nil
            Self.removeCopies()
            do {
                #if DEBUG
                let library = try DebugLibrary.make() ?? SpaceLibrary.shared()
                let services = DebugLibrary.services()
                #else
                let services = SyncServices.live()
                let library = try SpaceLibrary.shared()
                #endif
                let model = try await AppModel.start(library: library, services: services, fetcher: ModelFetcher())
                #if DEBUG
                await DebugLibrary.arrange(model)
                #endif
                model.watch = watch
                self.model = model
                if let link { self.link = nil; await model.open(link) }
                if UIApplication.shared.applicationState == .background { model.enterBackground() } else { await model.becomeActive() }
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
    
    /// The fonts of the bars UIKit draws.
    enum Appearance {
        @MainActor static func apply() {
            let bar = UINavigationBar.appearance()
            bar.largeTitleTextAttributes = [.font: KFont.ui(Theme.Typeface.display, 30, .largeTitle), .foregroundColor: UIColor(Color.kText)]
            bar.titleTextAttributes = [.font: KFont.ui(Theme.Typeface.text(.semibold), 17, .headline), .foregroundColor: UIColor(Color.kText)]
            UITextField.appearance(whenContainedInInstancesOf: [UISearchBar.self]).font = KFont.ui(Theme.Typeface.text(.regular), 17, .body)
        }
    }
    
    /// The menu bar of an iPad with a keyboard: every shortcut is listed there and by holding Command.
    struct KnodeCommands: Commands {
        var model: AppModel?
    
        /// The first run comes first: a sheet of the menu would take its place.
        private var waits: Bool { model?.sheet == .welcome }
    
        var body: some Commands {
            CommandGroup(replacing: .newItem) {
                Group {
                Button("New Note") { model?.newNote() }.keyboardShortcut("n")
                Button("Open an invitation…") { model?.sheet = .invitation }
                Button("New Space…") { model?.sheet = .newSpace }.keyboardShortcut("n", modifiers: [.command, .shift])
                Button("Record…") { model?.sheet = .record }.keyboardShortcut("r", modifiers: [.command, .shift])
            }.disabled(waits)
        }
        CommandGroup(replacing: .appSettings) {
            Button("Settings…") { model?.sheet = .settings }.keyboardShortcut(",").disabled(waits)
        }
        CommandGroup(after: .textEditing) {
            Button("Search") { model?.isSearching = true }.keyboardShortcut("f")
            Button("Read or Edit") { model?.toggleEditing?() }.keyboardShortcut("e").disabled(model?.toggleEditing == nil)
        }
        CommandMenu("Go") {
            Button("Recent") { model?.section = .recent }.keyboardShortcut("1")
            Button("All Notes") { model?.section = .all }.keyboardShortcut("2")
            Button("Recently Deleted") { model?.section = .deleted }.keyboardShortcut("3")
        }
    }
}
