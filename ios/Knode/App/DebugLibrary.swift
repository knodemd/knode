#if DEBUG
import Foundation
import KnodeCore

/// A library of its own for the UI tests and the screenshots, chosen with launch arguments, so they
/// never touch the notes in the simulator.
///
/// - `-knode-test-library <name>`: a folder of that name, emptied first.
/// - `-knode-demo`: example notes in it.
/// - `-knode-welcomed`: no welcome sheet.
/// - `-knode-open <title>`: opens that note.
/// - `-knode-edit`: and starts writing in it.
/// - `-knode-place <text>`: with the cursor before that text.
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
        try? FileManager.default.removeItem(at: folder)
        let suite = "knode-test-\(name)"
        UserDefaults().removePersistentDomain(forName: suite)
        let library = try SpaceLibrary(folder: folder.appending(path: "Spaces"), settings: SharedSettings(suite: suite))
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
        if let query = value("-knode-search") { model.query = query; model.isSearching = true }
        if let sheet = value("-knode-sheet").flatMap(AppModel.Sheet.init) { model.sheet = sheet }
    }
}
#endif
