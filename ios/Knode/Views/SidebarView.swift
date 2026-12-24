import KnodeCore
import SwiftUI

/// The spaces, and where to look in the one that is open.
struct SidebarView: View {
    @Environment(AppModel.self) private var model
    @State private var projects: [Project] = []
    @State private var tags: [TagCount] = []
    @State private var namingProject = false
    @State private var projectName = ""

    var body: some View {
        @Bindable var model = model
        List(selection: $model.section) {
            Section {
                row("Recent", .history, .recent)
                row("All Notes", .list, .all)
                row("Recently Deleted", .delete, .deleted)
            }
            Section {
                ForEach(tree, id: \.project.id) { item in
                    NavigationLink(value: ListSection.project(id: item.project.id, title: item.project.node.title)) {
                        Label {
                            Text(item.project.node.title).lineLimit(1)
                        } icon: { Glyph(.folder, points: 17.5) }
                            .badge(Int(item.project.notes))
                    }
                    .padding(.leading, CGFloat(item.depth) * 18)
                    .marked(model.section == .project(id: item.project.id, title: item.project.node.title))
                }
                if model.canWrite {
                    Button { projectName = ""; namingProject = true } label: { KLabel("New Project", glyph: .add, points: 17.5) }
                        .foregroundStyle(Color.kMuted)
                }
            } header: { header("Projects") }
            if !tags.isEmpty {
                Section {
                    ForEach(tags) { tag in
                        NavigationLink(value: ListSection.tag(tag.tag)) {
                            Label { Text(tag.tag).lineLimit(1) } icon: { Glyph(.tag, points: 17.5) }
                                .badge(Int(tag.nodes))
                        }
                        .marked(model.section == .tag(tag.tag))
                    }
                } header: { header("Tags") }
            }
        }
        .listStyle(.sidebar)
        .scrollContentBackground(.hidden)
        .background(Color.kBackground)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarLeading) { SpaceMenu() }
        }
        .safeAreaInset(edge: .bottom) { SyncFootnote().padding(.bottom, 8) }
        .task(id: model.revision) { await load() }
        .refreshable { await load() }
        .alert("New Project", isPresented: $namingProject) {
            TextField("Name", text: $projectName)
            Button("Cancel", role: .cancel) {}
            Button("Create") { Task { await createProject() } }
        }
    }

    private func row(_ title: LocalizedStringKey, _ glyph: KGlyph, _ section: ListSection) -> some View {
        NavigationLink(value: section) { KLabel(title, glyph: glyph, points: 17.5) }
            .marked(model.section == section)
    }

    private func header(_ title: LocalizedStringKey) -> some View {
        Text(title).kLabel().foregroundStyle(Color.kMuted)
    }

    /// The projects in order, each followed by those that are part of it.
    private var tree: [(project: Project, depth: Int)] {
        let ids = Set(projects.map(\.id))
        let children = Dictionary(grouping: projects) { $0.parent.flatMap { ids.contains($0) ? $0 : nil } }
        var out: [(Project, Int)] = []
        var seen: Set<String> = []
        func add(_ parent: String?, _ depth: Int) {
            for project in children[parent] ?? [] where seen.insert(project.id).inserted {
                out.append((project, min(depth, 3)))
                add(project.id, depth + 1)
            }
        }
        add(nil, 0)
        // Projects that are part of each other have no top: they are listed all the same.
        for project in projects where seen.insert(project.id).inserted { out.append((project, 0)) }
        return out
    }

    private func load() async {
        projects = (try? await model.store.projects()) ?? projects
        tags = (try? await model.store.tags()) ?? tags
    }

    private func createProject() async {
        let name = projectName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { return }
        do {
            let project = try await model.store.createProject(named: name)
            model.changed()
            model.section = .project(id: project.id, title: project.title)
        } catch { model.show(error) }
    }
}

private extension View {
    /// The chosen row, in Knode's indigo. The system would fill it with the tint, which is also the
    /// colour of the text.
    func marked(_ isChosen: Bool) -> some View {
        listRowBackground(Capsule().fill(isChosen ? Color.kHighlight : .clear))
            .foregroundStyle(Color.kText)
            .accessibilityAddTraits(isChosen ? .isSelected : [])
    }
}

/// Switches between spaces, and opens the settings.
struct SpaceMenu: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        Menu {
            Picker("Space", selection: Binding { model.space.id } set: { id in
                if let space = model.spaces.first(where: { $0.id == id }) { Task { await model.open(space) } }
            }) {
                ForEach(model.spaces) { space in
                    let status = model.sync.status(of: space.id)
                    if let sign = status.sign {
                        Label { Text(verbatim: space.label); Text(status.title) } icon: { Image(glyph: sign, points: 14) }.tag(space.id)
                    } else { Text(verbatim: space.label).tag(space.id) }
                }
            }
            .pickerStyle(.inline)
            Button { model.sheet = .newSpace } label: { KLabel("New Space", glyph: .add) }
            Button { model.sheet = .sync } label: { KLabel("Sync and people", glyph: .cloud) }
            Divider()
            Button { model.sheet = .settings } label: { KLabel("Settings", glyph: .settings) }
        } label: {
            // Its name, so it says where you are and that there may be others.
            HStack(spacing: 6) {
                if let icon = model.space.icon { Text(icon).accessibilityHidden(true) }
                Text(model.space.name).font(KFont.text(.body, .semibold)).lineLimit(1).truncationMode(.tail).frame(maxWidth: 180)
                Image(glyph: .down, points: 12).foregroundStyle(Color.kMuted)
            }
            .fixedSize()
            .padding(.horizontal, 4)
        }
        .accessibilityLabel("Space: \(model.space.name)")
        .accessibilityHint("Switches space and opens the settings")
        .accessibilityIdentifier("spaces")
    }
}

/// One line on how the space stands with the person's other devices.
struct SyncFootnote: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let status = model.sync.status(of: model.space.id)
        Button { model.sheet = .sync } label: {
            HStack(spacing: 8) {
                Glyph(status.glyph, points: 14).accessibilityHidden(true)
                Text(status.title)
            }
            .kMeta()
            .frame(minHeight: 44)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
    }
}
