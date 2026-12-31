import KnodeCore
import SwiftUI

/// Where what is shared goes, and a line about it.
struct ShareForm: View {
    let loader: SharedItems
    let finish: () -> Void
    let cancel: () -> Void

    private enum Phase: Equatable { case loading, ready, saving, saved, failed(String) }

    /// How much of what was shared is in the space.
    private struct Count: Equatable { var saved = 0, all = 0 }

    @State private var phase = Phase.loading
    @State private var library: SpaceLibrary?
    @State private var spaces: [SpaceRef] = []
    @State private var space = ""
    @State private var projects: [Project] = []
    @State private var project = ""
    @State private var comment = ""
    @State private var items: [IncomingItem] = []
    @State private var count = Count()
    /// Items the other app offered and could not hand over.
    @State private var unread = 0

    var body: some View {
        NavigationStack {
            KForm {
                Section {
                    ForEach(Array(items.enumerated()), id: \.offset) { _, item in row(item) }
                    if phase == .loading { ProgressView().frame(maxWidth: .infinity) }
                }
                Section { TextField("Add a note…", text: $comment, axis: .vertical).lineLimit(2...6).accessibilityIdentifier("share-comment") }
                Section {
                    Picker("Space", selection: $space) { ForEach(spaces) { Text(verbatim: $0.label) } }
                    if !projects.isEmpty {
                        Picker("Project", selection: $project) {
                            Text("None").tag("")
                            ForEach(projects) { Text($0.node.title).tag($0.id) }
                        }
                    }
                }
                if unread > 0 {
                    Section { Text("\(unread) of \(count.all) items couldn't be read, and will not be saved.").font(KFont.text(.subheadline)).foregroundStyle(Color.kDanger) }
                }
                if case .failed(let message) = phase {
                    Section { Text(message).font(KFont.text(.subheadline)).foregroundStyle(Color.kDanger) }
                }
            }
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(count.saved > 0 ? "Close" : "Cancel") { close() }.disabled(phase == .saving || (phase == .saved && unread == 0)) }
                ToolbarItem(placement: .confirmationAction) {
                    switch phase {
                    case .saving: ProgressView()
                    case .saved: Image(glyph: .done).accessibilityLabel("Saved")
                    default:
                        let cannot = phase == .loading || (items.isEmpty && comment.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty) || space.isEmpty
                        Button("Save") { Task { await save() } }.foregroundStyle(cannot ? Color.kMuted.opacity(0.5) : Color.kText).disabled(cannot).accessibilityIdentifier("share-save")
                    }
                }
            }
        }
        .task { await load() }
        .task(id: space) { await loadProjects() }
        .onReceive(NotificationCenter.default.publisher(for: .NSExtensionHostWillEnterForeground)) { _ in library?.gate.open() }
    }

    private var title: Text {
        if count.saved > 0, count.saved < count.all { return Text("\(count.saved) of \(count.all) saved") }
        return phase == .saved ? Text("Saved") : Text("Save to Knode")
    }

    private func close() {
        loader.removeCopies()
        if count.saved > 0 { finish() } else { cancel() }
    }

    @ViewBuilder private func row(_ item: IncomingItem) -> some View {
        switch item {
        case .text(let text): Label { Text(text).lineLimit(4) } icon: { Glyph(.text, points: 17.5) }
        case .link(let url, let title):
            Label {
                VStack(alignment: .leading, spacing: 3) {
                    if let title { Text(title).font(KFont.text(.body, .medium)).lineLimit(2) }
                    Text(url.absoluteString).font(KFont.text(.footnote)).foregroundStyle(Color.kMuted).lineLimit(1)
                }
            } icon: { Glyph(.link, points: 17.5) }
        case .file(let url):
            if Saver.media(of: url) == .photo, let picture = Thumbnail.of(url) {
                Image(uiImage: picture).resizable().scaledToFit()
                    .frame(maxWidth: .infinity, maxHeight: items.count == 1 ? 220 : 120)
                    .clipShape(.rect(cornerRadius: 12))
                    .accessibilityLabel(url.lastPathComponent)
            } else { fileRow(url) }
        }
    }

    @ViewBuilder private func fileRow(_ url: URL) -> some View {
            let glyph: KGlyph = switch Saver.media(of: url) { case .photo: .image; case .recording: .microphone; case .other: .file }
            Label { Text(url.lastPathComponent).lineLimit(1).truncationMode(.middle) } icon: { Glyph(glyph, points: 17.5) }
    }

    private func load() async {
        do {
            let library = try SpaceLibrary.shared()
            self.library = library
            if library.spaces().isEmpty {
                // Shared before the app was ever opened: its first space is made here.
                _ = try await library.create(named: String(localized: "Personal", comment: "The name of the first space"))
            }
            spaces = library.writableSpaces()
            space = library.defaultSpace(of: spaces)?.id ?? ""
            (items, unread) = await loader.load()
            count.all = items.count + unread
            phase = spaces.isEmpty ? .failed(String(localized: "You can only read the spaces on this device. Make one of your own in Knode to save here."))
                : items.isEmpty ? .failed(String(localized: "There is nothing here Knode can save.")) : .ready
        } catch { phase = .failed(error.localizedDescription) }
    }

    private func loadProjects() async {
        project = ""
        guard let library, let chosen = spaces.first(where: { $0.id == space }) else { return }
        let store = library.store(for: chosen)
        let found = await ExpiringActivity.run(library.gate) {
            let found = (try? await store.projects()) ?? []
            await store.release()
            return found
        }
        if space == chosen.id { projects = found }
    }

    private func save() async {
        guard let library, let chosen = spaces.first(where: { $0.id == space }) else { return }
        phase = .saving
        let store = library.store(for: chosen)
        // One link carries the title of the page; the rest names itself.
        let (items, comment, project) = (items, comment, project)
        let report = await ExpiringActivity.run(library.gate) {
            let report = await Saver(store: store).save(items, comment: comment, project: project.isEmpty ? nil : project)
            await store.release()
            return report
        }
        // Only what failed is offered again, so nothing is saved twice.
        self.items = report.failed
        count.saved = count.all - unread - report.failed.count
        if report.savedComment { self.comment = "" }
        if !report.nodes.isEmpty { library.settings.outsideChanges += 1 }
        if report.refused.isEmpty, unread == 0 {
            phase = .saved
            UINotificationFeedbackGenerator().notificationOccurred(.success)
            loader.removeCopies()
            try? await Task.sleep(for: .milliseconds(500))
            finish()
        } else {
            phase = report.refused.isEmpty ? .saved : .failed(report.refused.joined(separator: "\n"))
        }
    }
}
