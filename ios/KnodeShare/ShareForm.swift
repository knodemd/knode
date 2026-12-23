import KnodeCore
import SwiftUI

/// Where what is shared goes, and a line about it.
struct ShareForm: View {
    let loader: SharedItems
    let finish: () -> Void
    let cancel: () -> Void

    private enum Phase: Equatable { case loading, ready, saving, saved, failed(String) }

    @State private var phase = Phase.loading
    @State private var library: SpaceLibrary?
    @State private var spaces: [SpaceRef] = []
    @State private var space = ""
    @State private var projects: [Project] = []
    @State private var project = ""
    @State private var comment = ""
    @State private var items: [IncomingItem] = []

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
                if case .failed(let message) = phase {
                    Section { Text(message).font(KFont.text(.subheadline)).foregroundStyle(Color.kDanger) }
                }
            }
            .navigationTitle(phase == .saved ? "Saved" : "Save to Knode")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { loader.removeCopies(); cancel() }.disabled(phase == .saving || phase == .saved) }
                ToolbarItem(placement: .confirmationAction) {
                    switch phase {
                    case .saving: ProgressView()
                    case .saved: Image(glyph: .done).accessibilityLabel("Saved")
                    default: Button("Save") { Task { await save() } }.disabled(phase == .loading || items.isEmpty || space.isEmpty).accessibilityIdentifier("share-save")
                    }
                }
            }
        }
        .task { await load() }
        .task(id: space) { await loadProjects() }
    }

    @ViewBuilder private func row(_ item: IncomingItem) -> some View {
        switch item {
        case .text(let text): Label { Text(text).lineLimit(4) } icon: { Image(glyph: .text, points: 17.5) }
        case .link(let url, let title):
            Label {
                VStack(alignment: .leading, spacing: 3) {
                    if let title { Text(title).font(KFont.text(.body, .medium)).lineLimit(2) }
                    Text(url.absoluteString).font(KFont.text(.footnote)).foregroundStyle(Color.kMuted).lineLimit(1)
                }
            } icon: { Image(glyph: .link, points: 17.5) }
        case .file(let url):
            let glyph: KGlyph = switch Saver.media(of: url) { case .photo: .image; case .recording: .microphone; case .other: .file }
            Label { Text(url.lastPathComponent).lineLimit(1).truncationMode(.middle) } icon: { Image(glyph: glyph, points: 17.5) }
        }
    }

    private func load() async {
        do {
            let library = try SpaceLibrary.shared()
            self.library = library
            if library.spaces().isEmpty {
                // Shared before the app was ever opened: its first space is made here.
                _ = try await library.create(named: String(localized: "Personal", comment: "The name of the first space"))
            }
            spaces = library.spaces()
            space = library.defaultSpace()?.id ?? ""
            items = await loader.load()
            phase = items.isEmpty ? .failed(String(localized: "There is nothing here Knode can save.")) : .ready
        } catch { phase = .failed(error.localizedDescription) }
    }

    private func loadProjects() async {
        project = ""
        guard let library, let chosen = spaces.first(where: { $0.id == space }) else { return }
        let store = library.store(for: chosen)
        projects = (try? await store.projects()) ?? []
        await store.release()
    }

    private func save() async {
        guard let library, let chosen = spaces.first(where: { $0.id == space }) else { return }
        phase = .saving
        let store = library.store(for: chosen)
        // One link carries the title of the page; the rest names itself.
        let report = await Saver(store: store).save(items, comment: comment, project: project.isEmpty ? nil : project)
        await store.release()
        if !report.nodes.isEmpty { library.settings.outsideChanges += 1 }
        if report.refused.isEmpty {
            phase = .saved
            UINotificationFeedbackGenerator().notificationOccurred(.success)
            loader.removeCopies()
            try? await Task.sleep(for: .milliseconds(500))
            finish()
        } else {
            // What was saved is not offered again.
            if !report.nodes.isEmpty { items = [] }
            phase = .failed(report.refused.joined(separator: "\n"))
        }
    }
}
