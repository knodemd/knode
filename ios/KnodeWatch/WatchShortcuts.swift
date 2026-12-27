import AppIntents

struct WatchShortcuts: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(
            intent: RecordIntent(), phrases: ["Record with \(.applicationName)", "Record a voice note with \(.applicationName)"],
            shortTitle: "Record", systemImageName: "mic.fill"
        )
    }
}
