import SwiftUI

/// Search everything (Command-K): one field for notes, actions, projects, spaces and settings.
/// Up and Down move, Return opens, Escape closes; `>` lists only actions.
struct CommandPalette: View {
    @State var palette: CommandPaletteModel
    var close: () -> Void
    @Environment(\.kTheme) private var theme
    @FocusState private var focused: Bool
    @State private var isOpen = true

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: KRadius.card, style: .continuous)
        VStack(spacing: 0) {
            field
            KDivider()
            list
            KDivider()
            footer
        }
        .frame(width: 640)
        .background(shape.fill(theme.panel))
        .clipShape(shape)
        .overlay(shape.strokeBorder(theme.line))
        .shadow(color: .black.opacity(theme.isDark ? 0.5 : 0.18), radius: 36, y: 16)
        .accessibilityAddTraits(.isModal)
        .onAppear { focused = true }
        .onDisappear { isOpen = false }
    }

    private var field: some View {
        HStack(spacing: KSpace.x3) {
            KIcon(.search, size: .md, color: theme.mark)
            TextField("", text: $palette.query, prompt: Text("Search notes, or type what you want to do").foregroundStyle(theme.muted))
                .textFieldStyle(.plain)
                .font(KFont.ui(17))
                .foregroundStyle(theme.fg)
                .focused($focused)
                .onSubmit {
                    Task {
                        let item = await palette.choice()
                        // Closed meanwhile: nothing runs.
                        if isOpen { run(item) }
                    }
                }
                .onKeyPress(keys: [.upArrow, .downArrow], phases: [.down, .repeat]) { press in
                    guard let move = KListMove(key: press.key, modifiers: press.modifiers) else { return .ignored }
                    palette.move(move)
                    return .handled
                }
                .onKeyPress(.escape) {
                    close()
                    return .handled
                }
                .accessibilityLabel("Search everything")
            if palette.isSearching { KSpinner() }
        }
        .padding(.horizontal, KSpace.x5)
        .frame(height: 58)
    }

    private var list: some View {
        let groups = palette.groups, selected = palette.selected?.id
        return Group {
            if groups.isEmpty {
                VStack(spacing: KSpace.x1) {
                    Text(palette.isSearching ? "Looking" : "Nothing found").font(KFont.ui(14, .semibold)).foregroundStyle(theme.fg)
                    if !palette.isSearching {
                        Text("Try fewer words, or other ones.").font(KFont.ui(13)).foregroundStyle(theme.muted)
                    }
                }
                .frame(maxWidth: .infinity, minHeight: 120)
            } else {
                ScrollViewReader { proxy in
                    KScrollView {
                        VStack(alignment: .leading, spacing: 1) {
                            ForEach(groups) { group in
                                KSectionLabel(group.section.title)
                                    .padding(.horizontal, KSpace.x3)
                                    .padding(.top, group.id == groups.first?.id ? KSpace.x1 : KSpace.x3)
                                    .padding(.bottom, KSpace.x1)
                                ForEach(group.items) { item in
                                    PaletteRow(item: item, isSelected: item.id == selected) { run(item) }
                                        .id(item.id)
                                }
                            }
                        }
                        .padding(KSpace.x2)
                    }
                    .onChange(of: palette.cursor) { _, id in
                        // No animation: the keys are faster than one.
                        if let id { proxy.scrollTo(id) }
                    }
                }
            }
        }
        .frame(height: 380, alignment: .top)
    }

    private var footer: some View {
        HStack(spacing: KSpace.x4) {
            hint([.return], String(localized: "Open"))
            hint([.up, .down], String(localized: "Move"))
            hint([.char(">")], String(localized: "Only actions"))
            Spacer(minLength: 0)
            hint([.escape], String(localized: "Close"))
        }
        .padding(.horizontal, KSpace.x5)
        .frame(height: 38)
        .accessibilityHidden(true)
    }

    private func hint(_ keys: [KKey], _ title: String) -> some View {
        HStack(spacing: 6) {
            KKeyHint(keys)
            Text(title).font(KFont.ui(11.5)).foregroundStyle(theme.muted)
        }
    }

    /// Closes first: what runs may open a sheet, or another window.
    private func run(_ item: PaletteItem?) {
        guard let item else { return }
        close()
        item.run()
    }
}

private struct PaletteRow: View {
    var item: PaletteItem
    var isSelected: Bool
    var action: () -> Void
    @Environment(\.kTheme) private var theme
    @State private var hovering = false

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: KRadius.row, style: .continuous)
        Button(action: action) {
            HStack(spacing: KSpace.x3) {
                Group {
                    if let emoji = item.emoji { Text(emoji).font(KFont.ui(14)) } else { KIcon(item.glyph, size: .sm, color: isSelected ? theme.mark : theme.muted) }
                }
                .frame(width: 18)
                Text(item.title).font(KFont.ui(13.5, .medium)).foregroundStyle(theme.fg).lineLimit(1).layoutPriority(1)
                if let detail = item.detail {
                    Text(detail).font(KFont.ui(12)).foregroundStyle(theme.muted).lineLimit(1)
                }
                Spacer(minLength: KSpace.x2)
                if !item.keys.isEmpty { KKeyHint(item.keys) }
            }
            .padding(.horizontal, KSpace.x3)
            .frame(height: 36)
            .background(shape.fill(isSelected ? theme.highlight : hovering ? theme.hoverFill : .clear))
            .contentShape(shape)
        }
        .buttonStyle(KPlainButtonStyle())
        .onHover { hovering = $0 }
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}

/// Puts the palette over the main window, a little above its middle, and builds what it lists.
struct CommandPaletteHost: ViewModifier {
    @Environment(AppModel.self) private var model
    @Environment(RecordingController.self) private var recording
    @Environment(AgentsModel.self) private var agents
    @Environment(\.openSettings) private var openSettings
    @Environment(\.openWindow) private var openWindow
    @AppStorage("sidebarCollapsed") private var sidebarCollapsed = false
    @AppStorage(KAppearance.key) private var appearance = KAppearance.system
    @AppStorage(KColors.key) private var colors = KColors.knode

    func body(content: Content) -> some View {
        content.overlay(alignment: .top) {
            if model.isShowingPalette {
                ZStack(alignment: .top) {
                    Color.black.opacity(0.32)
                        .contentShape(Rectangle())
                        .onTapGesture { close() }
                        .accessibilityHidden(true)
                    CommandPalette(palette: CommandPaletteModel(commands: commands, recent: recent, findNotes: findNotes), close: close)
                        .padding(.top, 92)
                        .padding(.horizontal, KSpace.x6)
                }
            }
        }
    }

    private func close() { if model.isShowingPalette { model.togglePalette() } }

    // MARK: What it lists

    private var recent: [PaletteItem] {
        model.selectedSpace == nil ? [] : model.recentNotes.prefix(5).map { note($0, detail: excerpt($0)) }
    }

    private func findNotes(_ words: String) async -> [PaletteItem] {
        let found = await model.findEverywhere(words)
        let several = Set(found.map(\.space.id)).count > 1
        return found.map { found in
            note(found.hit.summary, in: found.space, detail: several ? found.space.name : excerpt(found.hit.summary))
        }
    }

    private func note(_ note: NodeSummary, in space: Space? = nil, detail: String?) -> PaletteItem {
        PaletteItem(id: "note/\(note.id)", section: .notes, title: note.title.isEmpty ? String(localized: "Untitled") : note.title, detail: detail,
                    glyph: note.kind == NodeKind.canvas ? .canvas : note.kind == NodeKind.project ? .folder : .note) {
            Task { await model.goToNote(note.id, in: space?.id) }
        }
    }

    private func excerpt(_ note: NodeSummary) -> String? {
        note.excerpt.isEmpty ? note.folder : note.excerpt.replacing("\n", with: " ")
    }

    private var commands: [PaletteItem] { actions + projects + spaces + settings }

    private var actions: [PaletteItem] {
        var items: [PaletteItem] = []
        func add(_ title: String, _ glyph: KGlyph, _ shortcut: KShortcut? = nil, words: String = "", suggested: Bool = false, when: Bool = true,
                 run: @escaping @MainActor () -> Void) {
            guard when else { return }
            items.append(PaletteItem(id: "action/\(title)", section: .actions, title: title, glyph: glyph, keys: shortcut?.keys ?? [], words: words, isSuggested: suggested, run: run))
        }
        let open = model.selectedSpace != nil, canWrite = open && !model.isReadOnly, note = model.editor != nil
        let ownURL = model.isShowingExample ? nil : model.selectedSpaceURL

        add(String(localized: "New note"), .add, .newNote, words: String(localized: "create write"), suggested: true, when: canWrite) { Task { await model.createNode() } }
        add(String(localized: "New canvas"), .canvas, .newCanvas, words: String(localized: "board draw"), when: canWrite && model.hasMap) { Task { await model.createCanvas() } }
        add(String(localized: "Record a meeting"), .record, .record, words: String(localized: "call audio transcribe"), suggested: true, when: recording.commandState.canStart) { record(.online(.allApps)) }
        add(String(localized: "Record in person"), .chat, .recordInPerson, words: String(localized: "voice memo audio transcribe"), when: recording.commandState.canStart) { record(.inPerson) }
        add(String(localized: "Connect your things"), .connect, words: String(localized: "sources mail messages calendar photos import"), suggested: true, when: ownURL != nil) { model.showConnectSources() }
        add(String(localized: "Connect your AIs"), .private, words: "claude codex cursor gemini chatgpt mcp", suggested: true) { model.showConnectAgents() }
        add(String(localized: "Connect a device"), .phone, words: String(localized: "iphone ipad phone tablet computer android qr code scan pair sync"), suggested: true, when: model.devices != nil) {
            model.connectingDevice = model.connectDevice(agents: agents)
        }
        add(String(localized: "Go to the space's home"), .home, .home, when: open) { Task { await model.goHome() } }
        add(model.mode == .graph ? String(localized: "Show notes") : String(localized: "Show the graph"), .map, .graph, words: String(localized: "map links"), when: open && model.hasMap) { model.toggleGraph() }
        add(String(localized: "Links of this note"), .link, .links, words: String(localized: "backlinks related"), when: note && model.links != nil) { model.toggleLinks() }
        add(String(localized: "Attachments of this note"), .attach, .attachments, words: String(localized: "files"), when: note && model.canAttach) { model.isShowingAttachments.toggle() }
        add(String(localized: "History of this note"), .history, .history, words: String(localized: "versions restore undo who changed"), when: note) { model.toggleHistory() }
        add(String(localized: "Delete this note"), .delete, words: String(localized: "remove trash"), when: note && model.canDeleteNotes) { model.askToDeleteNote() }
        add(String(localized: "New space"), .add, .newSpace) { model.sheet = .newSpace }
        add(String(localized: "Open space"), .folder, .openSpace, words: "knode") {
            if let url = SpacePanels.chooseSpace() { Task { await model.openSpace(at: url) } }
        }
        add(String(localized: "Bring in projects and notes"), .import, words: String(localized: "import obsidian notion folder markdown")) { model.sheet = .onboarding }
        if let url = ownURL {
            let name = model.selectedSpace?.name ?? ""
            add(String(localized: "Who can read \(name)"), .private, words: String(localized: "agent access permissions privacy")) { model.sheet = .access(url) }
            add(String(localized: "Folders and capture of \(name)"), .folder, words: String(localized: "conversations save chats")) { model.sheet = .folders(url) }
            add(String(localized: "Sync and people of \(name)"), .people, words: String(localized: "share invite team devices"), when: model.sync != nil) { model.sheet = .sync(url) }
            add(String(localized: "Recently Deleted"), .archive, words: String(localized: "trash bring back restore")) { model.sheet = .deleted(url) }
            add(String(localized: "Rename \(name)"), .edit, when: canWrite) { model.sheet = .rename(url) }
            add(String(localized: "Change the icon of \(name)"), .image, words: "emoji", when: canWrite) { model.sheet = .icon(url) }
        }
        add(sidebarCollapsed ? String(localized: "Show sidebar") : String(localized: "Hide sidebar"), .sidebar, .sidebar) { sidebarCollapsed.toggle() }
        for choice in KAppearance.allCases where choice != appearance {
            add(String(localized: "Appearance: \(choice.title)"), .show, words: String(localized: "theme mode night light dark")) {
                appearance = choice
                choice.apply()
            }
        }
        for choice in KColors.allCases where choice != colors {
            add(String(localized: "Palette: \(choice.title)"), .show, words: String(localized: "theme colors")) {
                colors = choice
                KColors.redraw()
            }
        }
        return items
    }

    private var projects: [PaletteItem] {
        let names = Dictionary(model.projects.map { ($0.id, $0.title) }) { first, _ in first }
        return model.projects.map { project in
            PaletteItem(id: "project/\(project.id)", section: .projects, title: project.title, detail: project.parent.flatMap { names[$0] }, glyph: .folder) {
                Task { await model.goToProject(project.id) }
            }
        }
    }

    private var spaces: [PaletteItem] {
        model.sidebarSpaces.enumerated().compactMap { index, item in
            guard !item.isMissing, item.url != model.selectedSpaceURL else { return nil }
            return PaletteItem(id: "space/\(item.url.absoluteString)", section: .spaces, title: item.name, glyph: .knode, emoji: item.icon,
                               keys: index < 9 ? [.command, .char(String(index + 1))] : [], isSuggested: true) {
                Task { await model.selectSpace(at: item.url) }
            }
        }
    }

    private var settings: [PaletteItem] {
        SettingsSearch.entries.map { entry in
            PaletteItem(id: "setting/\(entry.id)", section: .settings, title: entry.title, detail: entry.title == entry.tab.title ? nil : entry.tab.title,
                        glyph: entry.tab.glyph, words: entry.words) {
                SettingsTab.open(entry.tab, with: openSettings)
                SettingsTarget.shared.show(entry)
            }
        }
    }

    private func record(_ mode: RecordingMode) {
        recording.begin(mode)
        RecordingWindow.show(openWindow)
    }
}
