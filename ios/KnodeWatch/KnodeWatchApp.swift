import SwiftUI

@main
struct KnodeWatchApp: App {
    @State private var recorder = WatchRecorder.shared
    @State private var outbox = WatchOutbox.shared
    @Environment(\.scenePhase) private var phase

    init() {
        RecordIntent.start = { await WatchRecorder.shared.start(.voiceNote) }
        WatchOutbox.shared.open()
        #if DEBUG
        if ProcessInfo.processInfo.arguments.contains("-knode-live") { WatchRecorder.shared.pretend(4327) }
        #endif
    }

    var body: some Scene {
        WindowGroup {
            WatchRootView()
                .environment(recorder)
                .environment(outbox)
                .tint(.accentColor)
        }
        // The answers of the iPhone, with the app closed: the outbox hears them once it runs.
        .backgroundTask(.watchConnectivity) { await WatchOutbox.shared.listen() }
        .onChange(of: phase) { _, phase in if phase == .active { outbox.sendAgain() } }
    }
}
