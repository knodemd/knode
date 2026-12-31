import KnodeCore
import SwiftUI

/// The spaces, and where to look in the one that is open.
struct SidebarView: View {
    @Environment(AppModel.self) private var model
    @State private var projects: [Project] = []
    @State private var tags: [TagCount] = []
    @State private var namingProject = false
    @State private var projectName = ""
    @State private var renaming: Project?
    @State private var deleting: Project?

    var body: some View {
        @Bindable var model = model
        List(selection: $model.section) {
            Section {
                row("Recent", .history, .recent)
                row("All Notes", .list, .all)
                row("Recently Deleted", .delete, .deleted)
            }
            Section {
                ForEach(projects.tree, id: \.project.id) { item in
                    NavigationLink(value: ListSection.project(id: item.project.id, title: item.project.node.title)) {
                        SideLabel(title: Text(item.project.node.title), glyph: .folder)
                            .badge(Int(item.project.notes))
                    }
                    .padding(.leading, CGFloat(item.depth) * 18)
                    .contextMenu {
                        if model.canWrite {
                            Button { projectName = item.project.node.title; renaming = item.project } label: { KLabel("Rename", glyph: .edit) }
                            Divider()
                            Button(role: .destructive) { deleting = item.project } label: { KLabel("Delete", glyph: .delete) }.tint(.red)
                        }
                    }
                    .marked(model.section == .project(id: item.project.id, title: item.project.node.title))
                }
                if model.canWrite {
                    Button { projectName = ""; namingProject = true } label: { SideLabel(title: Text("New Project"), glyph: .add) }
                        .foregroundStyle(Color.kMuted)
                        .listRowBackground(Color.clear)
                }
            } header: { header("Projects") }
            if !tags.isEmpty {
                Section {
                    ForEach(tags) { tag in
                        NavigationLink(value: ListSection.tag(tag.tag)) {
                            SideLabel(title: Text(tag.tag), glyph: .tag)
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
        .safeAreaInset(edge: .bottom) { SyncFootnote().padding(.bottom, 8).frame(maxWidth: .infinity).background(Color.kBackground) }
        .task(id: model.revision) { await load() }
        .refreshable { await load(); await model.refresh() }
        .alert("New Project", isPresented: $namingProject) {
            TextField("Name", text: $projectName)
            Button("Cancel", role: .cancel) {}
            Button("Create") { Task { await createProject() } }
        }
        .alert("Rename Project", isPresented: Binding { renaming != nil } set: { if !$0 { renaming = nil } }, presenting: renaming) { project in
            TextField("Name", text: $projectName)
            Button("Cancel", role: .cancel) {}
            Button("Rename") { let name = projectName; Task { await model.renameProject(project, to: name) } }
        }
        .confirmationDialog("Delete the project “\(deleting?.node.title ?? "")”?", isPresented: Binding { deleting != nil } set: { if !$0 { deleting = nil } }, titleVisibility: .visible, presenting: deleting) { project in
            Button("Delete Project", role: .destructive) { Task { await model.delete(project.id, title: project.node.title) } }
        } message: { Text(verbatim: Self.whatDeletingDoes(to: $0)) }
    }

    /// What becomes of the notes of a project that is deleted, and of the projects in it.
    static func whatDeletingDoes(to project: Project) -> String {
        var says: [String] = []
        if project.notes > 0 { says.append(String(localized: "Its \(Int(project.notes)) notes are not deleted: they stay in the space, outside this project.")) }
        if project.projects > 0 { says.append(String(localized: "The projects inside it stay too, on their own.")) }
        says.append(String(localized: "Undo puts everything back as it was, and so does Bring Back in Recently Deleted."))
        return says.joined(separator: " ")
    }

    private func row(_ title: LocalizedStringKey, _ glyph: KGlyph, _ section: ListSection) -> some View {
        NavigationLink(value: section) { SideLabel(title: Text(title), glyph: glyph) }
            .marked(model.section == section)
    }

    private func header(_ title: LocalizedStringKey) -> some View {
        Text(title).kLabel().foregroundStyle(Color.kMuted)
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

/// A row of the sidebar. With the largest text its name takes the whole width, on two lines.
private struct SideLabel: View {
    var title: Text
    var glyph: KGlyph
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        if size.isAccessibilitySize {
            title.lineLimit(2).minimumScaleFactor(0.7).frame(maxWidth: .infinity, alignment: .leading)
        } else {
            Label { title.lineLimit(1) } icon: { Glyph(glyph, points: 17.5) }
        }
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
            Button { model.sheet = .devices } label: { KLabel("Devices", glyph: .cloud) }
            Button { model.sheet = .sharing } label: { KLabel("Sharing", glyph: .people) }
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
        Button { model.sheet = .devices } label: {
            HStack(spacing: 8) {
                Glyph(status.glyph, points: 14).accessibilityHidden(true)
                Text(status.title).lineLimit(2).minimumScaleFactor(0.7)
            }
            .kMeta()
            .padding(.horizontal, 16)
            .frame(minHeight: 44)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
    }
}
