import SwiftUI

/// Moves a project to another space: the space to go to, what would happen, then the result with
/// a way back.
struct MoveProjectSheet: View {
    @Bindable var move: ProjectMoveModel
    let close: () -> Void
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            if let done = move.move {
                KSheetTitle(kicker: "Moved", title: "\(move.title) is in \(done.to.name) now", close: close)
                KExplanation("You can also undo this later, from the project's history in \(done.to.name).")
                error
                HStack {
                    KButton("Undo", icon: .undo, kind: .secondary) { Task { if await move.undo() { close() } } }
                        .disabled(move.isBusy)
                    Spacer()
                    KButton("Done", kind: .primary, action: close).keyboardShortcut(.defaultAction)
                }
            } else {
                KSheetTitle(kicker: "Move project", title: "Move \(move.title) to another space", close: close)
                KDropdown(selection: Binding(get: { move.destination?.url }, set: { url in
                    Task { await move.choose(move.destinations.first { $0.url == url }) }
                }), options: [KOption(URL?.none, "Choose a space")] + move.destinations.map { KOption(URL?.some($0.url), $0.name) })
                    .disabled(move.isBusy)
                if let preview = move.preview {
                    details(preview)
                } else if move.destination != nil, move.errorMessage == nil {
                    KSpinner()
                }
                error
                HStack {
                    KButton("Cancel", kind: .secondary, action: close)
                        .disabled(move.isBusy)
                    Spacer()
                    KButton("Move project", kind: .primary) { Task { await move.confirm() } }
                        .keyboardShortcut(.defaultAction)
                        .disabled(!move.canMove)
                }
            }
        }
    }

    @ViewBuilder private var error: some View {
        if let message = move.errorMessage { KExplanation(message, size: 13) }
    }

    private func details(_ preview: ProjectMovePreview) -> some View {
        KScrollView {
            VStack(alignment: .leading, spacing: KSpace.x4) {
                if !preview.conflicts.isEmpty {
                    section("It cannot move now", preview.conflicts)
                }
                section("What moves", ProjectMoveModel.summary(of: preview))
                if !preview.crossing.isEmpty {
                    section("Links that do not cross spaces", preview.crossing.map { "\($0.fromTitle) to \($0.toTitle) (\($0.kind))" })
                }
                if !preview.stays.isEmpty {
                    section("What stays in \(preview.from.name)", preview.stays.map { "\($0.what): \($0.reason)" })
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(maxHeight: 280)
    }

    private func section(_ title: String, _ lines: [String]) -> some View {
        VStack(alignment: .leading, spacing: KSpace.x1) {
            KSectionLabel(title)
            ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
                Text(line).font(KFont.ui(13)).foregroundStyle(theme.fg).fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

/// Chooses the project a project or a note is part of.
struct ChangeParentSheet: View {
    @Bindable var choice: ParentChoice
    let close: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetTitle(kicker: "Project", title: "Where does \(choice.title) belong?",
                        message: "It becomes part of the project you choose, and of no other.", close: close)
            KDropdown(selection: $choice.parent, options: [KOption(Node.ID?.none, "No project")]
                + choice.options.map { KOption(Node.ID?.some($0.id), $0.title, icon: .folder) })
            if let message = choice.errorMessage { KExplanation(message, size: 13) }
            HStack {
                KButton("Cancel", kind: .secondary, action: close)
                Spacer()
                KButton("Save", kind: .primary) { Task { if await choice.apply() { close() } } }
                    .keyboardShortcut(.defaultAction)
                    .disabled(choice.isBusy)
            }
        }
    }
}

/// The menu of a project: its place in the space, and moving it to another.
@MainActor
func projectMenuEntries(_ project: ProjectSummary, model: AppModel) -> [KMenuEntry] {
    [
        .action("Open", icon: .folder) { Task { await model.selectProject(project.id) } },
        .divider,
        .action("Change parent…", icon: .folder, isEnabled: model.canChangeParent) { Task { await model.askForParent(of: project.id, title: project.title) } },
        .action("Move to space…", icon: .forward, isEnabled: model.canMoveProjects) { model.askToMove(project) },
    ]
}
