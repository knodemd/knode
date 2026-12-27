import AppIntents

/// Starts a voice note from outside the app: the control, Shortcuts, Siri and the Action button of
/// an Apple Watch Ultra. It opens the app, which shows that it records. In both targets: the
/// extension offers it and the app runs it.
struct RecordIntent: AppIntent {
    static let title: LocalizedStringResource = "Record a voice note"
    static let description = IntentDescription("Opens Knode and starts recording.")
    static let openAppWhenRun = true

    /// Set by the app.
    @MainActor static var start: (() async -> Void)?

    @MainActor
    func perform() async throws -> some IntentResult {
        await Self.start?()
        return .result()
    }
}
