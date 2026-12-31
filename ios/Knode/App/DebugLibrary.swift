#if DEBUG
import Foundation
import KnodeCore

/// A library of its own for the UI tests and the screenshots, chosen with launch arguments, so they
/// never touch the notes in the simulator.
///
/// - `-knode-test-library <name>`: a folder of that name, emptied first.
/// - `-knode-keep`: and not emptied, to start again where the last launch left it.
/// - `-knode-demo`: example notes in it.
/// - `-knode-welcomed`: no welcome sheet.
/// - `-knode-open <title>`: opens that note.
/// - `-knode-edit`: and starts writing in it.
/// - `-knode-place <text>`: with the cursor before that text.
/// - `-knode-live <step>`: shows the Live Activity of a recording in that state, with nothing recorded.
/// - `-knode-live-alert`: and three seconds later says it with a banner.
/// - `-knode-sheet <settings|devices|sharing|record|newSpace>`: opens that sheet.
enum DebugLibrary {
    static func value(_ name: String) -> String? {
        let arguments = ProcessInfo.processInfo.arguments
        guard let index = arguments.firstIndex(of: name), index + 1 < arguments.count else { return nil }
        return arguments[index + 1]
    }

    static func make() throws -> SpaceLibrary? {
        guard let name = value("-knode-test-library") else { return nil }
        let folder = FileManager.default.temporaryDirectory.appending(path: "Test \(name)", directoryHint: .isDirectory)
        let suite = "knode-test-\(name)"
        let keeps = ProcessInfo.processInfo.arguments.contains("-knode-keep")
        if !keeps {
            try? FileManager.default.removeItem(at: folder)
            UserDefaults().removePersistentDomain(forName: suite)
        }
        let library = try SpaceLibrary(folder: folder.appending(path: "Spaces"), settings: SharedSettings(suite: suite))
        if keeps { return library }
        library.settings.welcomed = ProcessInfo.processInfo.arguments.contains("-knode-welcomed")
        return library
    }

    /// With secrets of its own too: those in the Keychain outlive the app.
    static func services() -> SyncServices {
        var services = SyncServices.live()
        if let name = value("-knode-test-library") { services.secrets = DeviceKeychain(service: "md.knode.test.\(name)") }
        return services
    }

    @MainActor static func arrange(_ model: AppModel) async {
        if ProcessInfo.processInfo.arguments.contains("-knode-demo") { try? await DemoNotes.fill(model) }
        if let title = value("-knode-open") { await model.follow(title: title) }
        if ProcessInfo.processInfo.arguments.contains("-knode-edit") {
            // Once the note is on screen, which is after this returns.
            Task { 
                try? await Task.sleep(for: .seconds(1))
                if let place = value("-knode-place"), let note = model.openNote {
                    note.editFrom = (note.body as NSString).range(of: place).location
                }
                model.toggleEditing?()
            }
        }
        if let step = value("-knode-live").flatMap(RecordingAttributes.ContentState.Step.init) {
            // After the start put right what the last one left.
            Task {
                try? await Task.sleep(for: .seconds(1))
                let seconds: TimeInterval = value("-knode-live-seconds").flatMap(Double.init) ?? 754
                let attributes = RecordingAttributes(recording: "shot", kind: value("-knode-live-kind") == "meeting" ? .meeting : .voiceNote, title: value("-knode-live-title") ?? "Ideas for the garden")
                let state = RecordingAttributes.ContentState(step: step, seconds: seconds, clock: step == .recording ? .now - seconds : nil, progress: 0.4, hasText: step == .saved)
                try? SystemActivities().start(attributes, state, until: nil)
                guard ProcessInfo.processInfo.arguments.contains("-knode-live-alert") else { return }
                try? await Task.sleep(for: .seconds(3))
                await SystemActivities().update("shot", state, until: nil, alerts: true)
            }
        }
        if let query = value("-knode-search") { model.query = query; model.isSearching = true }
        if let sheet = value("-knode-sheet").flatMap(AppModel.Sheet.init) { model.sheet = sheet }
    }
}
#endif
