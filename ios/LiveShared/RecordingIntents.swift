import AppIntents

// The buttons of the Live Activity and the control. In both targets: the extension offers them and
// the app runs them, in its own process and without opening it. They may be used with the device
// locked: none of them shows a note or throws anything away.

@MainActor
enum RecordingCommands {
    enum Command { case pause, resume, stop }

    /// Set by the app.
    static var run: ((Command) async -> Void)?
    /// Starts a voice note. False when the app has to be open for it.
    static var start: (() async -> Bool)?
    /// The app is open: it asks for what is missing, or starts.
    static var startInApp: (() async -> Void)?
}

struct PauseRecordingIntent: LiveActivityIntent, AudioRecordingIntent {
    static let title: LocalizedStringResource = "Pause the recording"
    static let isDiscoverable = false
    static let authenticationPolicy = IntentAuthenticationPolicy.alwaysAllowed

    @MainActor func perform() async throws -> some IntentResult {
        await RecordingCommands.run?(.pause)
        return .result()
    }
}

struct ResumeRecordingIntent: LiveActivityIntent, AudioRecordingIntent {
    static let title: LocalizedStringResource = "Go on recording"
    static let isDiscoverable = false
    static let authenticationPolicy = IntentAuthenticationPolicy.alwaysAllowed

    @MainActor func perform() async throws -> some IntentResult {
        await RecordingCommands.run?(.resume)
        return .result()
    }
}

struct StopRecordingIntent: LiveActivityIntent, AudioRecordingIntent {
    static let title: LocalizedStringResource = "Stop and save the recording"
    static let isDiscoverable = false
    static let authenticationPolicy = IntentAuthenticationPolicy.alwaysAllowed

    @MainActor func perform() async throws -> some IntentResult {
        await RecordingCommands.run?(.stop)
        return .result()
    }
}

/// Starts a voice note: the control, the Action button, Shortcuts and Siri. The app opens only when
/// it has to ask something first, such as the consent of the first time.
struct StartVoiceNoteIntent: LiveActivityIntent, AudioRecordingIntent {
    static let title: LocalizedStringResource = "Record a voice note"
    static let description = IntentDescription("Starts a voice note in Knode.")
    static let supportedModes: IntentModes = [.background, .foreground(.dynamic)]
    static let authenticationPolicy = IntentAuthenticationPolicy.alwaysAllowed

    @MainActor func perform() async throws -> some IntentResult {
        guard let start = RecordingCommands.start, await start() else {
            try await continueInForeground(alwaysConfirm: false)
            await RecordingCommands.startInApp?()
            return .result()
        }
        return .result()
    }
}
