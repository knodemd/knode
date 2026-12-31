import KnodeCore
import SwiftUI

/// Chooses the project a note is part of. One tap moves it, and Undo takes it back.
struct MoveToProjectView: View {
    let note: NoteToMove
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    /// Nothing until they are read.
    @State private var projects: [Project]?
    @State private var current: [Node.ID] = []
    @State private var namingProject = false
    @State private var projectName = ""

    var body: some View {
        NavigationStack {
            KForm {
                if let projects {
                    Section { row(Text("No project"), .close, isChosen: current.isEmpty) { await model.move(note, to: nil) } }
                    Section {
                        ForEach(projects.tree, id: \.project.id) { item in
                            let project = (id: item.project.id, title: item.project.node.title)
                            row(Text(verbatim: project.title), .folder, isChosen: current.contains(project.id)) { await model.move(note, to: project) }
                                .padding(.leading, CGFloat(item.depth) * 18)
                        }
                        Button { projectName = ""; namingProject = true } label: { label(Text("New Project"), .add) }
                    } header: { Text("Projects").kLabel().foregroundStyle(Color.kMuted) }
                }
            }
            .navigationTitle("Move to Project")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
            .alert("New Project", isPresented: $namingProject) {
                TextField("Name", text: $projectName)
                Button("Cancel", role: .cancel) {}
                Button("Create") { Task { await createProject() } }
            }
        }
        .presentationDetents([.medium, .large])
        .presentationBackground(Color.kBackground)
        .task {
            do {
                current = try await model.store.projects(of: note.id)
                projects = try await model.store.projects().holding(note.id)
            } catch { model.show(error) }
        }
    }

    private func row(_ title: Text, _ glyph: KGlyph, isChosen: Bool, move: @escaping () async -> Void) -> some View {
        Button { dismiss(); Task { await move() } } label: {
            label(title, glyph, isChosen: isChosen)
        }
        .accessibilityAddTraits(isChosen ? .isSelected : [])
    }

    private func label(_ title: Text, _ glyph: KGlyph, isChosen: Bool = false) -> some View {
        HStack(spacing: 12) {
            Glyph(glyph, points: 17.5).accessibilityHidden(true)
            title.multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading)
            if isChosen { Glyph(.done, points: 14).foregroundStyle(Color.kBrand).accessibilityHidden(true) }
        }
        .foregroundStyle(Color.kText)
        .contentShape(.rect)
    }

    private func createProject() async {
        let name = projectName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { return }
        do {
            let project = try await model.store.createProject(named: name)
            dismiss()
            await model.move(note, to: (project.id, project.title))
        } catch { model.show(error) }
    }
}
