import Foundation
import Observation
import SwiftUI

/// Files other apps give to Knode, with Open With, on its Dock icon or from the Share menu: they
/// wait until the person chooses the space they go into.
@MainActor
@Observable
final class IncomingFiles {
    private(set) var files: [URL] = []

    /// Takes a file to add, or returns false when it is something else to open, such as a space.
    func take(_ url: URL) -> Bool {
        guard url.isFileURL, url.pathExtension.lowercased() != "knode", MediaImporter.accepts([url]) else { return false }
        // Several files come one at a time, and an app may give the same one twice.
        if !files.contains(url.standardizedFileURL) { files.append(url.standardizedFileURL) }
        return true
    }

    func clear() { files = [] }

    /// What is about to be added, by name when it is one file.
    var summary: String {
        files.count == 1 ? files[0].lastPathComponent : String(localized: "\(files.count) files")
    }
}

/// Asks which space the files another app gave go into.
struct IncomingFilesSheet: View {
    let incoming: IncomingFiles
    @Environment(AppModel.self) private var model
    @Environment(MediaImporter.self) private var media
    @State private var destination: URL?

    private var spaces: [SpaceItem] { model.sidebarSpaces.filter { !$0.isExample && !$0.isMissing } }
    /// The space chosen, or else the one open, or the default one.
    private var chosen: URL? {
        destination
            ?? spaces.first { $0.url.standardizedFileURL == model.selectedSpace?.url?.standardizedFileURL }?.url
            ?? spaces.first(where: \.isDefault)?.url
            ?? spaces.first?.url
    }

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetTitle(kicker: String(localized: "Add to Knode"), title: String(localized: "Add \(incoming.summary)"),
                        message: spaces.isEmpty ? String(localized: "Create or open a space first, then add it again.")
                            : String(localized: "Choose the space. The originals are kept unchanged in it and read on this Mac."),
                        close: incoming.clear)
            if !spaces.isEmpty {
                KDropdown(selection: Binding(get: { chosen }, set: { destination = $0 }),
                          options: spaces.map { KOption(URL?.some($0.url), $0.name) })
            }
            HStack {
                KButton(String(localized: "Cancel"), kind: .secondary, action: incoming.clear)
                Spacer()
                KButton(String(localized: "Add"), kind: .primary, action: add)
                    .keyboardShortcut(.defaultAction)
                    .disabled(chosen == nil || media.isAdding)
            }
        }
    }

    private func add() {
        guard let chosen else { return }
        let files = incoming.files
        incoming.clear()
        Task {
            await model.selectSpace(at: chosen)
            guard model.selectedSpace?.url?.standardizedFileURL == chosen.standardizedFileURL else { return }
            await media.addToSelectedSpace(files, model: model)
        }
    }
}
