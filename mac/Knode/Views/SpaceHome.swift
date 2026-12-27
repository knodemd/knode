import KnodeBrand
import SwiftUI

/// What a space shows while no note is open: what to do next, the notes to pick up again and its
/// projects. An empty space shows its first three steps instead.
struct SpaceHome: View {
    @Environment(AppModel.self) private var model
    @Environment(RecordingController.self) private var recording
    @Environment(\.openWindow) private var openWindow
    @Environment(\.kTheme) private var theme

    private var isEmpty: Bool { model.hasLoadedNotes && model.recentNotes.isEmpty && model.projects.isEmpty }

    var body: some View {
        KScrollView {
            VStack(alignment: .leading, spacing: KSpace.x8) {
                header
                if isEmpty, !model.isReadOnly { firstSteps } else { actions }
                if !model.recentNotes.isEmpty { recent }
                if !topProjects.isEmpty { projects }
            }
            .padding(.horizontal, KSpace.x10)
            .padding(.vertical, KSpace.x10)
            .frame(maxWidth: 880, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .background(alignment: .top) {
            KGround()
                .frame(height: 260)
                .mask(LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom))
        }
        .background(theme.bg)
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: KSpace.x3) {
            if let icon = model.selectedSpace?.icon {
                Text(icon).font(.system(size: 34))
            } else {
                KnodeMark().foregroundStyle(theme.mark).frame(height: 28)
            }
            Text(model.selectedSpace?.name ?? "").kBlockStyle(34).foregroundStyle(theme.fg).lineLimit(2)
                .accessibilityAddTraits(.isHeader)
            Text(summary).font(KFont.ui(14)).foregroundStyle(theme.muted)
        }
    }

    private var summary: String {
        // A line as tall, so nothing moves when the notes come.
        if !model.hasLoadedNotes { return " " }
        if isEmpty { return model.isReadOnly ? String(localized: "Nothing here yet.") : String(localized: "Ready in three steps.") }
        let count = model.recentNotes.count
        // The list holds the most recent notes only: say so when it is full.
        let full = model.listLimit.map { count >= $0 } ?? false
        let notes = full ? String(localized: "More than \(count) notes") : String(localized: "\(count) notes")
        return model.projects.isEmpty ? notes : "\(notes) · \(String(localized: "\(model.projects.count) projects"))"
    }

    // MARK: Actions

    private var actions: some View {
        HStack(spacing: KSpace.x3) {
            if !model.isReadOnly {
                HomeTile(glyph: .add, title: String(localized: "New note"), keys: KShortcut.newNote.keys) { Task { await model.createNode() } }
            }
            HomeTile(glyph: .search, title: String(localized: "Search everything"), keys: KShortcut.palette.keys) { model.togglePalette() }
            if recording.commandState.canStart, !model.isReadOnly {
                HomeTile(glyph: .record, title: String(localized: "Record a meeting"), keys: KShortcut.record.keys) {
                    recording.begin(.online(.allApps))
                    RecordingWindow.show(openWindow)
                }
            }
            if !model.isShowingExample {
                HomeTile(glyph: .connect, title: String(localized: "Connect your things")) { model.showConnectSources() }
            }
        }
        // As tall as the tallest: in a narrow window a title takes two lines.
        .fixedSize(horizontal: false, vertical: true)
    }

    private var firstSteps: some View {
        VStack(spacing: KSpace.x3) {
            HomeStep(number: 1, title: String(localized: "Bring in what you know"),
                     detail: String(localized: "Your mail, messages, calendar and notes, each only if you connect it."),
                     button: String(localized: "Connect your things")) { model.showConnectSources() }
            HomeStep(number: 2, title: String(localized: "Connect your AIs"),
                     detail: String(localized: "Knode finds the ones on this Mac. You choose what each one may read."),
                     button: String(localized: "Connect")) { model.showConnectAgents() }
            HomeStep(number: 3, title: String(localized: "Ask, or write the first note"),
                     detail: String(localized: "In a new chat, ask one AI what you told another."),
                     button: String(localized: "New note")) { Task { await model.createNode() } }
        }
    }

    // MARK: Notes and projects

    private var recent: some View {
        VStack(alignment: .leading, spacing: KSpace.x3) {
            KSectionLabel(String(localized: "Pick up where you left off"))
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 230), spacing: KSpace.x3, alignment: .top)], spacing: KSpace.x3) {
                ForEach(model.recentNotes.prefix(6)) { node in
                    HomeCard { Task { await model.goToNote(node.id) } } content: {
                        VStack(alignment: .leading, spacing: 6) {
                            Text(node.title.isEmpty ? String(localized: "Untitled") : node.title)
                                .font(KFont.ui(14, .semibold)).foregroundStyle(theme.fg).lineLimit(1)
                            Text(node.excerpt.isEmpty ? String(localized: "No text yet") : node.excerpt)
                                .font(KFont.ui(12.5)).foregroundStyle(theme.muted).lineLimit(2, reservesSpace: true).lineSpacing(2)
                            Text(min(node.updatedAt, .now.addingTimeInterval(-1)), format: .relative(presentation: .named))
                                .kLineStyle(9.5).foregroundStyle(theme.muted)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .kContextMenu { noteMenuEntries(node.id, model: model) }
                }
            }
        }
    }

    /// The projects at the top with the most notes.
    private var topProjects: [ProjectSummary] {
        let known = Set(model.projects.map(\.id))
        return Array(model.projects.filter { $0.parent.map { !known.contains($0) } ?? true }.sorted { $0.notes > $1.notes }.prefix(9))
    }

    private var projects: some View {
        VStack(alignment: .leading, spacing: KSpace.x3) {
            KSectionLabel(String(localized: "Projects"))
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 230), spacing: KSpace.x3)], spacing: KSpace.x3) {
                ForEach(topProjects) { project in
                    HomeCard { Task { await model.goToProject(project.id) } } content: {
                        HStack(spacing: KSpace.x2) {
                            KIcon(.folder, size: .sm, color: theme.mark)
                            Text(project.title).font(KFont.ui(13, .semibold)).foregroundStyle(theme.fg).lineLimit(1)
                            Spacer(minLength: 0)
                            Text("\(project.notes)").font(KFont.mono(11)).foregroundStyle(theme.muted)
                        }
                    }
                    .kContextMenu { projectMenuEntries(project, model: model) }
                }
            }
        }
    }
}

/// A card that is one button: its edge takes the colour of the brand under the pointer.
private struct HomeCard<Content: View>: View {
    var action: () -> Void
    @ViewBuilder var content: Content
    @Environment(\.kTheme) private var theme
    @State private var hovering = false

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: KRadius.control, style: .continuous)
        Button(action: action) {
            content
                .padding(KSpace.x4)
                .background(shape.fill(theme.panel))
                .overlay(shape.strokeBorder(hovering ? theme.indigo : theme.line))
                .contentShape(shape)
        }
        .buttonStyle(KPlainButtonStyle())
        .onHover { hovering = $0 }
    }
}

/// Something to do from the home of a space: its icon, its name and its keys.
private struct HomeTile: View {
    var glyph: KGlyph
    var title: String
    var keys: [KKey] = []
    var action: () -> Void
    @Environment(\.kTheme) private var theme

    var body: some View {
        HomeCard(action: action) {
            VStack(alignment: .leading, spacing: KSpace.x4) {
                HStack {
                    KIcon(glyph, size: .md, color: theme.mark)
                    Spacer(minLength: 0)
                    if !keys.isEmpty { KKeyHint(keys) }
                }
                Text(title).font(KFont.ui(13, .semibold)).foregroundStyle(theme.fg).lineLimit(2).multilineTextAlignment(.leading)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        }
    }
}

private struct HomeStep: View {
    var number: Int
    var title: String
    var detail: String
    var button: String
    var action: () -> Void
    @Environment(\.kTheme) private var theme

    var body: some View {
        KCard(padding: KSpace.x4) {
            HStack(spacing: KSpace.x4) {
                Text("\(number)").kBlockStyle(24).foregroundStyle(theme.mark).frame(width: 28)
                KSettingText(title: title, detail: detail)
                KButton(button, kind: number == 1 ? .primary : .secondary, action: action).fixedSize()
            }
        }
    }
}
