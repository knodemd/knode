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
                KSheetTitle(kicker: String(localized: "Moved"), title: String(localized: "\(move.title) is in \(done.to.name) now"), close: close)
                KExplanation(String(localized: "You can also undo this later, from the project's history in \(done.to.name)."))
                error
                HStack {
                    KButton(String(localized: "Undo"), icon: .undo, kind: .secondary) { Task { if await move.undo() { close() } } }
                        .disabled(move.isBusy)
                    Spacer()
                    KButton(String(localized: "Done"), kind: .primary, action: close).keyboardShortcut(.defaultAction)
                }
            } else {
                KSheetTitle(kicker: String(localized: "Move project"), title: String(localized: "Move \(move.title) to another space"), close: close)
                KDropdown(selection: Binding(get: { move.destination?.url }, set: { url in
                    Task { await move.choose(move.destinations.first { $0.url == url }) }
                }), options: [KOption(URL?.none, String(localized: "Choose a space"))] + move.destinations.map { KOption(URL?.some($0.url), $0.name) })
                    .disabled(move.isBusy)
                if let preview = move.preview {
                    details(preview)
                } else if move.destination != nil, move.errorMessage == nil {
                    KSpinner()
                }
                error
                HStack {
                    KButton(String(localized: "Cancel"), kind: .secondary, action: close)
                        .disabled(move.isBusy)
                    Spacer()
                    KButton(String(localized: "Move project"), kind: .primary) { Task { await move.confirm() } }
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
                    section(String(localized: "It cannot move now"), preview.conflictTexts)
                }
                section(String(localized: "What moves"), ProjectMoveModel.summary(of: preview))
                if move.syncs {
                    KExplanation(String(localized: "It leaves \(preview.from.name) on every device, also for the people in that space. They find its notes in Recently Deleted."), size: 13)
                }
                if !preview.crossing.isEmpty {
                    section(String(localized: "Links that will be lost"), preview.crossing.map { String(localized: "\($0.fromTitle) to \($0.toTitle) (\($0.kind))") })
                }
                if !preview.stays.isEmpty {
                    section(String(localized: "What stays in \(preview.from.name)"), preview.stays.map { "\($0.what): \($0.reasonText)" })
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
            KSheetTitle(kicker: String(localized: "Project"), title: String(localized: "Where does \(choice.title) belong?"),
                        message: String(localized: "It becomes part of the project you choose, and of no other."), close: close)
            KDropdown(selection: $choice.parent, options: [KOption(Node.ID?.none, String(localized: "No project"))]
                + choice.options.map { KOption(Node.ID?.some($0.id), $0.title, icon: .folder) })
            if let message = choice.errorMessage { KExplanation(message, size: 13) }
            HStack {
                KButton(String(localized: "Cancel"), kind: .secondary, action: close)
                Spacer()
                KButton(String(localized: "Save"), kind: .primary) { Task { if await choice.apply() { close() } } }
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
        .action(String(localized: "Open"), icon: .folder) { Task { await model.selectProject(project.id) } },
        .divider,
        .action(String(localized: "Change parent…"), icon: .folder, isEnabled: model.canChangeParent) { Task { await model.askForParent(of: project.id, title: project.title) } },
        .action(String(localized: "Move to space…"), icon: .forward, isEnabled: model.canMoveProjects) { model.askToMove(project) },
    ]
}
