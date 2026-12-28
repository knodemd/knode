import AppKit
import KnodeBrand
import SwiftUI

/// Which sidebar shows: every space, or the notes of the open space.
enum SidebarLevel: Hashable {
    case spaces, space
}

/// The main window: one sidebar at a time on the left, our top bar, and the open note, the graph
/// or a canvas.
struct ContentView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.kTheme) private var theme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @AppStorage("sidebarCollapsed") private var collapsed = false
    @State private var level: SidebarLevel = .spaces
    @State private var overlays = KOverlays()
    @AppStorage("didOfferGuidedOnboarding") private var didOfferGuidedOnboarding = false
    @AppStorage("didOfferConnectSources") private var didOfferConnectSources = false

    var body: some View {
        @Bindable var model = model
        HStack(spacing: 0) {
            if !collapsed {
                Sidebar(level: $level, collapse: toggleSidebar)
                    .frame(width: 260)
                    .transition(reduceMotion ? .opacity : .move(edge: .leading))
                KDivider(.vertical)
            }
            VStack(spacing: 0) {
                TopBar(collapsed: collapsed, expand: toggleSidebar)
                KDivider()
                RecordingBar()
                MainArea()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(theme.bg)
        .background(WindowChrome())
        .ignoresSafeArea()
        .onChange(of: model.selectedSpaceID, initial: true) { _, id in
            withAnimation(KMotion.animation(reduceMotion: reduceMotion)) { level = id == nil ? .spaces : .space }
        }
        .kSheet(item: $model.ownSheet) { sheet in
            switch sheet {
            case .newSpace: NewSpaceSheet()
            case .rename(let url): RenameSpaceSheet(url: url)
            case .icon(let url): SpaceIconSheet(url: url)
            default: EmptyView()
            }
        }
        .kSheet(item: $model.panelSheet, width: nil) { sheet in
            switch sheet {
            case .access(let url): SpaceAccessSheet(url: url)
            case .folders(let url): SpaceFoldersSheet(url: url)
            case .sync(let url): SpaceSyncSheet(url: url)
            case .deleted(let url): RecentlyDeletedSheet(url: url) { if model.sheet != nil { model.sheet = nil } }
            case .onboarding: OnboardingSheet()
            case .onboardingReview(let url): OnboardingSheet(existing: url)
            case .connectAgents: ConnectAgentsSheet()
            case .connectSources: ConnectSourcesSheet()
            default: EmptyView()
            }
        }
        .kSheet(isPresented: Binding(get: { !model.incoming.files.isEmpty }, set: { if !$0 { model.incoming.clear() } }), width: 460) {
            IncomingFilesSheet(incoming: model.incoming)
        }
        .kSheet(item: $model.shownProjectMove, width: 500) { move in
            MoveProjectSheet(move: move) { model.shownProjectMove = nil }
        }
        .kSheet(item: $model.parentToChange, width: 440) { choice in
            ChangeParentSheet(choice: choice) { model.parentToChange = nil }
        }
        .kSheet(item: $model.spaceToRemove, width: 460) { item in
            RemoveSpaceCard(item: item)
        }
        .kConfirm(Binding(
            get: { model.noteToDelete.map { deleteConfirmation($0, model: model) } },
            set: { if $0 == nil { model.noteToDelete = nil } }
        ))
        .kConfirm(Binding(
            get: { model.linksLeft.map { endLinksConfirmation($0, model: model) } },
            set: { if $0 == nil { model.linksLeft = nil } }
        ))
        .kSheet(isPresented: Binding(get: { model.errorMessage != nil }, set: { if !$0 { model.errorMessage = nil } }), width: 400) {
            VStack(alignment: .leading, spacing: KSpace.x5) {
                KSheetHeader(title: String(localized: "Something went wrong"), message: model.errorMessage)
                HStack {
                    Spacer()
                    KButton("OK", kind: .primary) { model.errorMessage = nil }
                        .keyboardShortcut(.defaultAction)
                }
            }
        }
        .kSheet(isPresented: $model.isShowingDeletedNotes, width: nil) {
            if let deleted = model.deletedNotes {
                DeletedNotesSheet(deleted: deleted)
            }
        }
        .modifier(CommandPaletteHost())
        .kToasts(model.toasts)
        .kOverlayHost(overlays)
        .onChange(of: overlays.isPresenting) { _, presenting in model.hasOverlay = presenting }
        // What waits for an answer goes in place of the palette, never under it.
        .onChange(of: model.isPresenting) { _, presenting in
            if presenting, model.isShowingPalette { model.togglePalette() }
        }
        .onChange(of: model.invitation?.id) { openInvitation() }
        .onAppear { openInvitation() }
        .onChange(of: model.connectingDevice?.id) {
            guard let connect = model.connectingDevice else { return }
            model.connectingDevice = nil
            overlays.show(.connectDevice(connect), of: connect.devices.sync)
        }
        .onChange(of: model.noteToShare) { shareNote() }
        .task {
            if !didOfferGuidedOnboarding, model.sheet == nil {
                didOfferGuidedOnboarding = true
                model.sheet = .onboarding
            }
        }
        .onChange(of: model.sheet) { closed, now in
            // Once, after the first run's sheets: Connect your things.
            let hasSpace = model.sidebarSpaces.contains { !$0.isExample && !$0.isMissing }
            if AppModel.shouldOfferConnectSources(after: closed, now: now, offered: didOfferConnectSources, hasSpace: hasSpace) {
                didOfferConnectSources = true
                model.sheet = .connectSources
            }
        }
    }

    /// Shows the invitation the system or a menu asked to open.
    private func openInvitation() {
        guard let invitation = model.invitation else { return }
        model.invitation = nil
        overlays.show(.open(invitation), of: invitation.sync)
    }

    private func shareNote() {
        guard let note = model.noteToShare else { return }
        model.noteToShare = nil
        guard let sync = model.sync, let space = model.selectedSpace?.url else { return }
        overlays.show(.share(note.id, title: note.title, space: space), of: sync)
    }

    private func toggleSidebar() {
        withAnimation(KMotion.animation(reduceMotion: reduceMotion)) { collapsed.toggle() }
    }
}

extension AppModel {
    /// The sheets drawn with our own sheet at their own width: new space, rename and icon.
    var ownSheet: SpaceSheet? {
        get { sheet.flatMap { $0.isPanel ? nil : $0 } }
        set { if newValue != nil || !(sheet?.isPanel ?? false) { sheet = newValue } }
    }

    /// The sheets that set their own width: agent access and folders.
    var panelSheet: SpaceSheet? {
        get { sheet.flatMap { $0.isPanel ? $0 : nil } }
        set { if newValue != nil || (sheet?.isPanel ?? false) { sheet = newValue } }
    }
}

extension SpaceSheet {
    fileprivate var isPanel: Bool {
        switch self {
        case .access, .folders, .sync, .deleted, .onboarding, .onboardingReview, .connectAgents, .connectSources: true
        case .newSpace, .rename, .icon: false
        }
    }
}

/// Asks before deleting a note.
@MainActor
private func deleteConfirmation(_ note: NoteDeletion, model: AppModel) -> KConfirmation {
    KConfirmation(
        title: String(localized: "Delete “\(note.title)”?"),
        message: String(localized: "Its links go with it. You can bring it back, with its links, from Recently Deleted in the Space menu."),
        confirmTitle: String(localized: "Delete"),
        isDestructive: true,
        confirmIcon: .delete
    ) {
        Task { await model.deleteNote(note.id) }
    }
}

/// Offers to end the links that still show a note that was just deleted.
@MainActor
private func endLinksConfirmation(_ left: LinksLeft, model: AppModel) -> KConfirmation {
    let names = left.links.map { link in
        switch link.shows {
        case "space": String(localized: "All the notes of \(link.title ?? "")")
        case "project": String(localized: "The project \(link.title ?? "")")
        default: String(localized: "This note")
        }
    }
    return KConfirmation(
        title: String(localized: "\(left.links.count) links still show “\(left.note.title)”"),
        message: String(localized: "It is deleted here, but whoever has the link can still read it: \(names.formatted()). Ending a link ends all it shows. Links made on other devices can't be known here."),
        confirmTitle: String(localized: "End the links"),
        cancelTitle: String(localized: "Keep them"),
        isDestructive: true,
        confirmIcon: .stop
    ) {
        Task {
            guard let sync = model.sync else { return }
            if await !sync.stopSharing(left.links) { model.errorMessage = sync.errorMessage }
        }
    }
}

/// What can be done to a note, in its context menu in the list.
@MainActor
func noteMenuEntries(_ id: Node.ID, model: AppModel) -> [KMenuEntry] {
    [
        .action(String(localized: "Open"), icon: .note) { model.selectedNodeID = id },
        .action(String(localized: "Change project…"), icon: .folder, isEnabled: model.canChangeParent) {
            let title = (model.nodes + model.projectNotes).first { $0.id == id }?.title ?? String(localized: "this note")
            Task { await model.askForParent(of: id, title: title) }
        },
        .action(String(localized: "Link to share…"), icon: .link, isEnabled: model.canShareNotes) {
            let title = (model.nodes + model.projectNotes).first { $0.id == id }?.title ?? ""
            model.noteToShare = NoteDeletion(id: id, title: title)
        },
        .divider,
        .action(String(localized: "Delete…"), icon: .delete, shortcut: [.command, .char("⌫")], isDestructive: true, isEnabled: model.canDeleteNotes) {
            model.askToDeleteNote(id)
        },
    ]
}

/// Asks before taking a space off the sidebar.
private struct RemoveSpaceCard: View {
    @Environment(AppModel.self) private var model
    let item: SpaceItem

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(
                kicker: String(localized: "Remove space"),
                title: String(localized: "Remove \(item.name) from the list?"),
                message: String(localized: "Its files stay where they are. Unless you stop capturing into it, Knode still knows the space and captures the conversations of its folders into it.")
            )
            HStack(spacing: KSpace.x2) {
                KButton(String(localized: "Cancel")) { model.spaceToRemove = nil }
                Spacer()
                KButton(String(localized: "Remove and stop capturing"), kind: .destructive) {
                    model.spaceToRemove = nil
                    Task { await model.removeFromList(item.url, forget: true) }
                }
                Button {
                    model.spaceToRemove = nil
                    Task { await model.removeFromList(item.url) }
                } label: {
                    Text("Remove from list")
                }
                .buttonStyle(KButtonStyle(kind: .primary))
                .keyboardShortcut(.defaultAction)
            }
        }
    }
}

// MARK: - Top bar

/// Our title bar: the traffic lights, where the window is, and the panels of the open note.
private struct TopBar: View {
    @Environment(AppModel.self) private var model
    @Environment(\.kTheme) private var theme
    let collapsed: Bool
    let expand: () -> Void

    var body: some View {
        @Bindable var model = model
        HStack(spacing: KSpace.x2) {
            if collapsed {
                Color.clear.frame(width: WindowChrome.trafficLightsWidth - KSpace.x3)
                KIconButton(.sidebar, title: String(localized: "Show sidebar"), keys: KShortcut.sidebar.keys, action: expand)
            }
            breadcrumb
            Spacer(minLength: KSpace.x4)
            RecordButton()
            if model.editor != nil, model.canvas == nil, model.mode == .notes {
                KIconButton(.link, title: KShortcut.links.title, keys: KShortcut.links.keys, isActive: model.isShowingLinks) { model.toggleLinks() }
                    .disabled(model.links == nil)
                KIconButton(.attach, title: KShortcut.attachments.title, keys: KShortcut.attachments.keys, isActive: model.isShowingAttachments) {
                    model.isShowingAttachments.toggle()
                }
                .disabled(!model.canAttach)
                KIconButton(.history, title: KShortcut.history.title, keys: KShortcut.history.keys, isActive: model.isShowingHistory) { model.toggleHistory() }
                if model.canDeleteNotes {
                    KIconButton(.delete, title: String(localized: "Delete Note…")) { model.askToDeleteNote() }
                }
            }
        }
        .padding(.horizontal, KSpace.x3)
        .frame(height: WindowChrome.barHeight)
        .background {
            theme.bg
                .gesture(WindowDragGesture())
                .onTapGesture(count: 2) { NSApp.keyWindow?.zoom(nil) }
        }
    }

    @ViewBuilder private var breadcrumb: some View {
        if let space = model.selectedSpace {
            HStack(spacing: KSpace.x2) {
                Text(space.name).kLineStyle(11).foregroundStyle(theme.muted).lineLimit(1)
                if let current {
                    KIcon(.forward, size: .xs, color: theme.line)
                    Text(current).font(KFont.ui(13, .medium)).foregroundStyle(theme.fg).lineLimit(1)
                }
            }
            .padding(.leading, collapsed ? KSpace.x1 : KSpace.x3)
        }
    }

    private var current: String? {
        if model.mode == .graph { return String(localized: "Graph") }
        guard let editor = model.editor else { return model.showsProjects ? model.selectedProject?.title : nil }
        return editor.title.isEmpty ? String(localized: "Untitled") : editor.title
    }
}

// MARK: - Main area

private struct MainArea: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if model.mode == .graph, let graph = model.graph {
            GraphScreen(graph: graph)
                .id(graph.spaceID)
        } else if let editor = model.editor, let canvas = model.canvas {
            CanvasScreen(canvas: canvas, editor: editor)
                .id(canvas.nodeID)
        } else if let editor = model.editor {
            NoteView(editor: editor)
                .id(editor.nodeID)
        } else if model.selectedSpace == nil {
            WelcomeView()
        } else if let project = model.selectedProject, model.showsProjects {
            ProjectPage(project: project)
                .id(project.id)
        } else {
            SpaceHome()
                .id(model.selectedSpaceID)
        }
    }
}

// MARK: - Sidebar

/// The one sidebar: the spaces, or the notes of the open space. Opening a space slides its notes
/// in; back returns to the spaces.
private struct Sidebar: View {
    @Environment(AppModel.self) private var model
    @Environment(\.kTheme) private var theme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Binding var level: SidebarLevel
    let collapse: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Spacer()
                KIconButton(.sidebar, title: String(localized: "Hide sidebar"), keys: KShortcut.sidebar.keys, action: collapse)
            }
            .padding(.horizontal, KSpace.x3)
            .frame(height: WindowChrome.barHeight)
            .background {
                theme.panel
                    .gesture(WindowDragGesture())
                    .onTapGesture(count: 2) { NSApp.keyWindow?.zoom(nil) }
            }
            ZStack {
                if level == .space, model.selectedSpace != nil {
                    SpaceSidebar(back: { go(.spaces) })
                        .transition(reduceMotion ? .opacity : .move(edge: .trailing))
                } else {
                    SpacesSidebar(open: { go(.space) })
                        .transition(reduceMotion ? .opacity : .move(edge: .leading))
                }
            }
            .frame(maxHeight: .infinity)
            .clipped()
        }
        .background(theme.panel)
    }

    private func go(_ level: SidebarLevel) {
        withAnimation(KMotion.animation(reduceMotion: reduceMotion)) { self.level = level }
    }
}

/// Every space: the Knode logo, the list, and new or open at the bottom.
private struct SpacesSidebar: View {
    @Environment(AppModel.self) private var model
    @Environment(\.kTheme) private var theme
    let open: () -> Void
    /// The space the keyboard is on. Moving it does not open the space; a click or Return does.
    @State private var cursor: URL?
    @FocusState private var listFocused: Bool
    @Environment(\.openSettings) private var openSettingsAction

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            KnodeLogo(markColor: theme.mark, height: 15)
                .foregroundStyle(theme.fg)
                .padding(.horizontal, KSpace.x5)
                .padding(.top, KSpace.x1)
                .padding(.bottom, KSpace.x6)
            SidebarLink(glyph: .search, title: String(localized: "Search everything"), keys: KShortcut.palette.keys) { model.togglePalette() }
                .padding(.horizontal, KSpace.x2)
                .padding(.bottom, KSpace.x4)
            KSectionLabel(String(localized: "Spaces"))
                .padding(.horizontal, KSpace.x5)
                .padding(.bottom, KSpace.x2)
            if model.sidebarSpaces.isEmpty {
                KExplanation(String(localized: "None yet. A space is one file with everything in it."))
                    .padding(.horizontal, KSpace.x5)
            }
            KScrollView {
                LazyVStack(spacing: 2) {
                    ForEach(Array(model.sidebarSpaces.enumerated()), id: \.element.id) { index, item in
                        SpaceRow(item: item, number: index + 1, sync: model.sync, isSelected: item.url == model.selectedSpaceURL,
                                 isFocused: listFocused && item.url == cursor) {
                            openSpace(item.url)
                        }
                        .kContextMenu { spaceMenuEntries(item, model: model) }
                        .id(item.url)
                    }
                }
                .padding(.horizontal, KSpace.x2)
                .padding(.bottom, KSpace.x2)
            }
            .kKeyboardList(ids: model.sidebarSpaces.map(\.url), selection: cursor, focus: $listFocused,
                           select: { cursor = $0 }, activate: openSpace)
            VStack(alignment: .leading, spacing: 1) {
                if model.isShowingExample {
                    ExampleNotice().padding(.bottom, KSpace.x2)
                }
                SidebarLink(glyph: .add, title: String(localized: "New space"), keys: KShortcut.newSpace.keys) { model.sheet = .newSpace }
                SidebarLink(glyph: .folder, title: String(localized: "Open space"), keys: KShortcut.openSpace.keys) {
                    if let url = SpacePanels.chooseSpace() { Task { await model.openSpace(at: url) } }
                }
                SidebarLink(glyph: .import, title: String(localized: "Bring in projects and notes")) { model.sheet = .onboarding }
                SidebarLink(glyph: .connect, title: String(localized: "Connect your things")) { model.showConnectSources() }
                SidebarLink(glyph: .settings, title: String(localized: "Settings"), keys: [.command, .char(",")]) { openSettings(nil) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(KSpace.x2)
            .overlay(alignment: .top) { KDivider() }
        }
        .onAppear {
            model.reloadDefaultSpace()
            cursor = model.selectedSpaceURL
            if !KFocus.isEditingText { listFocused = true }
        }
    }

    /// A click or Return opens the space: its notes slide in once it is selected, also when
    /// selecting it takes a moment, such as opening it in the store first.
    private func openSpace(_ url: URL) {
        cursor = url
        if isSelected(url) {
            open()
            return
        }
        Task {
            await model.selectSpace(at: url)
            if isSelected(url) { open() }
        }
    }

    private func isSelected(_ url: URL) -> Bool {
        guard let selected = model.selectedSpaceURL else { return false }
        return selected == url || selected == url.standardizedFileURL
    }

    private func openSettings(_ tab: SettingsTab?) { SettingsTab.open(tab, with: openSettingsAction) }
}

/// Somewhere to go or something to do, as a line of the sidebar. Its keys show under the pointer.
struct SidebarLink: View {
    let glyph: KGlyph
    let title: String
    var keys: [KKey] = []
    var isSelected = false
    let action: () -> Void
    @Environment(\.kTheme) private var theme
    @State private var hovering = false

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: KRadius.small, style: .continuous)
        Button(action: action) {
            HStack(spacing: KSpace.x2) {
                KIcon(glyph, size: .sm, color: isSelected ? theme.mark : theme.muted).frame(width: 18)
                Text(title).font(KFont.ui(13, isSelected ? .semibold : .medium)).foregroundStyle(theme.fg).lineLimit(1)
                Spacer(minLength: KSpace.x1)
                if hovering, !keys.isEmpty { KKeyHint(keys) }
            }
            .padding(.horizontal, KSpace.x3)
            .frame(height: 30)
            .background(shape.fill(isSelected ? theme.highlight : hovering ? theme.hoverFill : .clear))
            .contentShape(shape)
        }
        .buttonStyle(KPlainButtonStyle())
        .onHover { hovering = $0 }
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}

/// One space in the sidebar: its icon, its name, and a mark on the default space.
struct SpaceRow: View {
    let item: SpaceItem
    let number: Int
    var sync: SyncModel?
    var isSelected = false
    var isFocused = false
    var action: () -> Void = {}
    @Environment(\.kTheme) private var theme
    @State private var hovering = false

    var body: some View {
        KRow(isSelected: isSelected, isFocused: isFocused, action: action) {
            SpaceIconView(icon: item.icon)
                .frame(width: 18)
            Text(item.name)
                .font(KFont.ui(13, isSelected ? .semibold : .medium))
                .foregroundStyle(item.isMissing ? theme.muted : theme.fg)
                .lineLimit(1)
            Spacer(minLength: KSpace.x1)
            if item.isDefault {
                KIcon(.pin, size: .xs, color: theme.mark)
                    .kTooltip(String(localized: "Default space: agents and capture write here"))
                    .accessibilityLabel("Default space for agents")
            }
            if let entry = sync?.entry(for: item.url), let sync {
                SyncBadge(sign: sync.sign(of: entry), peopleWaiting: entry.person?.managesPeople == true ? entry.peopleWaiting ?? 0 : 0)
            }
            if item.isMissing {
                KIcon(.warning, size: .xs, color: theme.muted)
                    .kTooltip(String(localized: "Not found where it was"))
            }
            if hovering, number <= 9 {
                KKeyHint([.command, .char(String(number))])
            }
        }
        .onHover { hovering = $0 }
        .kTooltip(item.isExample ? String(localized: "Example space, kept in memory") : item.url.path(percentEncoded: false))
    }
}

/// The emoji of a space, or the Knode icon when it has none.
struct SpaceIconView: View {
    let icon: String?
    @Environment(\.kTheme) private var theme

    var body: some View {
        if let icon {
            Text(icon).font(KFont.ui(14))
        } else {
            KIcon(.knode, size: .sm, color: theme.mark)
        }
    }
}

/// What can be done to a space, in its context menu in the sidebar.
@MainActor
func spaceMenuEntries(_ item: SpaceItem, model: AppModel) -> [KMenuEntry] {
    let canWrite = !item.isMissing && model.sync?.isReadOnly(item.url) != true
    var entries: [KMenuEntry] = [
        .action(String(localized: "Rename"), icon: .edit, isEnabled: canWrite) { model.sheet = .rename(item.url) },
        .action(String(localized: "Choose icon"), icon: .image, isEnabled: canWrite) { model.sheet = .icon(item.url) },
    ]
    if !item.isExample {
        entries.append(.divider)
        if model.sync != nil {
            entries.append(.action(String(localized: "Sync and people"), icon: .people, isEnabled: !item.isMissing) { model.sheet = .sync(item.url) })
        }
        entries.append(.action(String(localized: "Agent access"), icon: .`private`, isEnabled: !item.isMissing) { model.sheet = .access(item.url) })
        entries.append(.action(String(localized: "Folders and capture"), icon: .folder, isEnabled: !item.isMissing) { model.sheet = .folders(item.url) })
        entries.append(.action(String(localized: "Recently Deleted"), icon: .delete, isEnabled: !item.isMissing) { model.sheet = .deleted(item.url) })
        if FileManager.default.fileExists(atPath: item.url.appending(path: "onboarding.json").path(percentEncoded: false)) {
            entries.append(.action(String(localized: "Review import / archive"), icon: .folder) { model.sheet = .onboardingReview(item.url) })
        }
        if item.isDefault {
            entries.append(.action(String(localized: "Stop using for agents and capture"), icon: .pin) { model.setDefaultSpace(nil) })
        } else {
            entries.append(.action(String(localized: "Use for agents and capture"), icon: .pin, isEnabled: !item.isMissing) { model.setDefaultSpace(item.url) })
        }
        entries.append(.action(String(localized: "Show in Finder"), icon: .show, isEnabled: !item.isMissing) {
            NSWorkspace.shared.activateFileViewerSelecting([item.url])
        })
    }
    entries.append(.divider)
    entries.append(.action(String(localized: "Remove from list"), icon: .close, isDestructive: true) {
        if item.isExample {
            Task { await model.removeFromList(item.url) }
        } else {
            model.spaceToRemove = item
        }
    })
    return entries
}

/// What can be done to a space, in the Space menu of the menu bar.
struct SpaceMenuItems: View {
    @Environment(AppModel.self) private var model
    let item: SpaceItem

    var body: some View {
        let isReadOnly = model.sync?.isReadOnly(item.url) == true
        Button("Rename…") { model.sheet = .rename(item.url) }
            .disabled(item.isMissing || isReadOnly)
        Button("Choose Icon…") { model.sheet = .icon(item.url) }
            .disabled(item.isMissing || isReadOnly)
        if !item.isExample {
            Divider()
            if model.sync != nil {
                Button("Sync and People…") { model.sheet = .sync(item.url) }
                    .disabled(item.isMissing)
            }
            Button("Agent Access…") { model.sheet = .access(item.url) }
                .disabled(item.isMissing)
            Button("Folders and Capture…") { model.sheet = .folders(item.url) }
                .disabled(item.isMissing)
            Button("Recently Deleted…") { model.sheet = .deleted(item.url) }
                .disabled(item.isMissing)
            if item.isDefault {
                Button("Stop Using for Agents and Capture") { model.setDefaultSpace(nil) }
            } else {
                Button("Use for Agents and Capture") { model.setDefaultSpace(item.url) }
                    .disabled(item.isMissing)
            }
            Button("Show in Finder") {
                NSWorkspace.shared.activateFileViewerSelecting([item.url])
            }
            .disabled(item.isMissing)
        }
        Divider()
        Button("Remove from List…") {
            if item.isExample {
                Task { await model.removeFromList(item.url) }
            } else {
                model.spaceToRemove = item
            }
        }
    }
}

/// Says plainly that the example space is not saved.
struct ExampleNotice: View {
    @Environment(\.kTheme) private var theme

    var body: some View {
        HStack(alignment: .top, spacing: KSpace.x2) {
            KIcon(.info, size: .xs, color: theme.muted).padding(.top, 2)
            Text("Example space: notes kept in memory, nothing is saved.")
                .font(KFont.ui(12))
                .foregroundStyle(theme.muted)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, KSpace.x2)
    }
}

/// The notes of the open space: back to the spaces, its name, search, the list, and new note,
/// graph and canvas at the bottom.
private struct SpaceSidebar: View {
    @Environment(AppModel.self) private var model
    @Environment(\.kTheme) private var theme
    let back: () -> Void
    @FocusState private var searchFocused: Bool
    @FocusState private var listFocused: Bool
    @Environment(\.openSettings) private var openSettingsAction

    var body: some View {
        @Bindable var model = model
        let item = model.sidebarSpaces.first { $0.url == model.selectedSpaceURL }
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: KSpace.x2) {
                KIconButton(.back, title: String(localized: "All spaces"), action: back)
                SpaceIconView(icon: item?.icon)
                Text(model.selectedSpace?.name ?? "")
                    .kBlockStyle(17)
                    .foregroundStyle(theme.fg)
                    .lineLimit(1)
                Spacer(minLength: 0)
                if let item {
                    KMenuButton(entries: { spaceMenuEntries(item, model: model) }) {
                        KIcon(.more, size: .sm)
                    }
                    .accessibilityLabel("Space actions")
                }
            }
            .padding(.leading, KSpace.x2)
            .padding(.trailing, KSpace.x2)
            .padding(.bottom, KSpace.x3)

            HStack(spacing: KSpace.x1) {
                KSearchField(placeholder: String(localized: "Search"), text: $model.searchText, hint: KShortcut.find.keys,
                             focus: $searchFocused, onSubmit: { enterList() })
                    // Down from the search field goes on to the first result, as Return does.
                    .onKeyPress(.downArrow) { enterList() ? .handled : .ignored }
                SearchModeButton()
            }
            .padding(.horizontal, KSpace.x3)
            .background {
                Button("Search") { searchFocused = true }
                    .keyboardShortcut(.find)
                    .opacity(0)
                    .accessibilityHidden(true)
            }

            VStack(spacing: KSpace.x2) {
                if model.isReadOnly {
                    HStack(alignment: .firstTextBaseline, spacing: KSpace.x2) {
                        KIcon(.show, size: .xs, color: theme.muted).accessibilityHidden(true)
                        KExplanation(String(localized: "You can only read this space. Whoever runs it can change that."))
                    }
                    .padding(.horizontal, KSpace.x2)
                    .padding(.top, KSpace.x1)
                }
                if let deleted = model.deletedNotes, !deleted.waiting.isEmpty {
                    DeletedNotesBanner(deleted: deleted) { model.isShowingDeletedNotes = true }
                        .clipShape(RoundedRectangle(cornerRadius: KRadius.row, style: .continuous))
                }
                if !model.searchText.isEmpty, let note = model.searchResults?.note {
                    SearchNoteBanner(note: note)
                        .clipShape(RoundedRectangle(cornerRadius: KRadius.row, style: .continuous))
                }
            }
            .padding(.horizontal, KSpace.x3)
            .padding(.top, KSpace.x2)

            if model.searchResults == nil {
                VStack(spacing: 1) {
                    SidebarLink(glyph: .home, title: String(localized: "Home"), keys: KShortcut.home.keys, isSelected: model.isHome) { Task { await model.goHome() } }
                    if model.hasMap {
                        SidebarLink(glyph: .map, title: String(localized: "Graph"), keys: KShortcut.graph.keys, isSelected: model.mode == .graph) { model.toggleGraph() }
                    }
                    if !model.isShowingExample {
                        SidebarLink(glyph: .import, title: String(localized: "Sources")) { openSettings(.sources) }
                    }
                }
                .padding(.horizontal, KSpace.x2)
            }

            if !model.projects.isEmpty, model.searchResults == nil {
                KSegmented(selection: $model.listMode, options: [
                    KOption(SidebarListMode.projects, String(localized: "Projects"), icon: .folder),
                    KOption(SidebarListMode.recent, String(localized: "Recent"), icon: .history),
                ])
                .frame(maxWidth: .infinity)
                .padding(.horizontal, KSpace.x3)
                .padding(.top, KSpace.x3)
            }

            // The recent notes come under their dates, which are label enough.
            if model.searchResults != nil || model.showsProjects {
                KSectionLabel(sectionTitle) {
                    Text(sectionCount)
                        .font(KFont.mono(11))
                        .foregroundStyle(theme.muted)
                }
                .padding(.horizontal, KSpace.x5)
                .padding(.top, KSpace.x3)
                .padding(.bottom, KSpace.x1)
            }

            NoteList(focus: $listFocused)
                .frame(maxHeight: .infinity)
                .mediaDropTarget()

            HStack(spacing: 0) {
                if !model.isReadOnly {
                    KButton(String(localized: "New note"), icon: .add, kind: .primary, size: .small) {
                        Task { await model.createNode() }
                    }
                    .fixedSize()
                    if model.hasMap {
                        KIconButton(.canvas, title: KShortcut.newCanvas.title, keys: KShortcut.newCanvas.keys) { Task { await model.createCanvas() } }
                            .padding(.leading, KSpace.x1)
                    }
                }
                Spacer(minLength: 0)
                KIconButton(.search, title: KShortcut.palette.title, keys: KShortcut.palette.keys) { model.togglePalette() }
                KIconButton(.settings, title: String(localized: "Settings"), keys: [.command, .char(",")]) { openSettings(nil) }
            }
            .padding(KSpace.x3)
            .overlay(alignment: .top) { KDivider() }
        }
    }

    private func openSettings(_ tab: SettingsTab?) { SettingsTab.open(tab, with: openSettingsAction) }

    /// Opens the first note of the list, unless one in it is open, and gives the list the keys.
    @discardableResult
    private func enterList() -> Bool {
        let ids = model.noteListIDs
        guard let first = ids.first else { return false }
        if model.selectedNodeID.map(ids.contains) != true { model.selectedNodeID = first }
        listFocused = true
        return true
    }
}

extension AppModel {
    /// The notes the sidebar lists, in order: the search results while searching, else the recent notes.
    var noteListIDs: [Node.ID] {
        searchResults?.hits.map(\.id) ?? recentNotes.map(\.id)
    }
}

extension SpaceSidebar {
    private var sectionTitle: String {
        if model.searchResults != nil { return String(localized: "Results") }
        if model.showsProjects { return model.selectedProject?.title ?? String(localized: "Projects") }
        return String(localized: "Notes")
    }

    private var sectionCount: String {
        if let results = model.searchResults { return "\(results.hits.count)" }
        return "\(model.selectedProject?.notes ?? model.projects.count)"
    }
}

/// How search finds notes: by words and meaning, by words, or by meaning.
private struct SearchModeButton: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        KMenuButton(entries: {
            [.section(String(localized: "Search by"))] + SearchMode.allCases.map { mode in
                .action(mode.title, isChecked: model.searchMode == mode) { model.searchMode = mode }
            }
        }) {
            KIcon(.filter, size: .sm)
        }
        .kTooltip(String(localized: "Search by \(model.searchMode.title.lowercased()): \(model.searchMode.explanation)"))
        .accessibilityLabel("Search by \(model.searchMode.title)")
    }
}

/// The notes of the space newest first, or the search results.
private struct NoteList: View {
    @Environment(AppModel.self) private var model
    @Environment(\.kTheme) private var theme
    let focus: FocusState<Bool>.Binding
    /// The note the keyboard is on. It opens a moment after the keys stop, so holding Down runs
    /// through the list without opening every note on the way.
    @State private var cursor: Node.ID?

    var body: some View {
        if model.showsProjects {
            ProjectList()
        } else if (model.searchResults == nil ? model.recentNotes : model.nodes).isEmpty {
            VStack(spacing: KSpace.x2) {
                KIcon(model.searchText.isEmpty ? .note : .search, size: .lg, color: theme.muted)
                Text(model.searchText.isEmpty ? String(localized: "No notes yet") : String(localized: "Nothing found")).font(KFont.ui(13, .semibold))
                Text(model.searchText.isEmpty ? String(localized: "Notes you and your agents write appear here.") : String(localized: "No note matches “\(model.searchText)”."))
                    .font(KFont.ui(12))
                    .foregroundStyle(theme.muted)
                    .multilineTextAlignment(.center)
            }
            .padding(KSpace.x6)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            KScrollView {
                LazyVStack(spacing: 2) {
                    if let results = model.searchResults {
                        ForEach(results.hits) { hit in
                            KRow(isSelected: model.selectedNodeID == hit.id, isFocused: isFocused(hit.id), action: { choose(hit.id) }) {
                                SearchResultRow(hit: hit)
                            }
                            .kContextMenu { noteMenuEntries(hit.id, model: model) }
                            .draggable(hit.id)
                            .id(hit.id)
                        }
                    } else {
                        ForEach(model.recentGroups) { group in
                            KSectionLabel(group.title)
                                .padding(.horizontal, KSpace.x3)
                                .padding(.top, KSpace.x3)
                                .padding(.bottom, 2)
                            ForEach(group.notes) { node in
                                KRow(isSelected: model.selectedNodeID == node.id, isFocused: isFocused(node.id), action: { choose(node.id) }) {
                                    NodeRow(node: node)
                                }
                                .kContextMenu { noteMenuEntries(node.id, model: model) }
                                .draggable(node.id)
                                .id(node.id)
                            }
                        }
                    }
                }
                .padding(.horizontal, KSpace.x2)
                .padding(.bottom, KSpace.x2)
            }
            .kKeyboardList(ids: model.noteListIDs, selection: cursor ?? model.selectedNodeID, focus: focus,
                           select: { cursor = $0 }, activate: edit)
            // Command-Delete, and Edit > Delete while the list has the keys; in the note's text
            // they stay the text's own.
            .onKeyPress(.delete, phases: .down) { press in
                guard press.modifiers == .command, let id = cursor ?? model.selectedNodeID else { return .ignored }
                model.askToDeleteNote(id)
                return .handled
            }
            .onDeleteCommand {
                if let id = cursor ?? model.selectedNodeID { model.askToDeleteNote(id) }
            }
            .onAppear {
                cursor = model.selectedNodeID
                if !KFocus.isEditingText { focus.wrappedValue = true }
            }
            .onChange(of: model.selectedNodeID) { _, id in cursor = id }
            .task(id: cursor) {
                guard let cursor, cursor != model.selectedNodeID else { return }
                try? await Task.sleep(for: .milliseconds(80))
                guard !Task.isCancelled else { return }
                await model.openNode(cursor)
            }
        }
    }

    private func isFocused(_ id: Node.ID) -> Bool {
        focus.wrappedValue && (cursor ?? model.selectedNodeID) == id
    }

    /// A click opens the note and gives the list the keys, so Up and Down go on from there.
    private func choose(_ id: Node.ID) {
        cursor = id
        model.selectedNodeID = id
        focus.wrappedValue = true
    }

    /// Return: opens the note if it is not open yet, then puts the caret in its source.
    private func edit(_ id: Node.ID) {
        Task {
            await model.openNode(id)
            // One pass for the note view to come on screen.
            try? await Task.sleep(for: .milliseconds(30))
            KFocus.focusNoteEditor()
        }
    }
}

/// A note in the list: its title, when it changed, and how it starts.
struct NodeRow: View {
    let node: NodeSummary
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 6) {
                if node.kind == NodeKind.canvas {
                    KIcon(.canvas, size: .xs, color: theme.mark)
                        .accessibilityLabel("Canvas")
                }
                Text(node.title.isEmpty ? String(localized: "Untitled") : node.title)
                    .font(KFont.ui(13, .semibold))
                    .foregroundStyle(theme.fg)
                    .lineLimit(1)
                    .layoutPriority(1)
                if let folder = node.folder {
                    Text(folder)
                        .font(KFont.ui(11))
                        .foregroundStyle(theme.muted)
                        .lineLimit(1)
                        .truncationMode(.head)
                        .help(node.path ?? folder)
                }
                Spacer(minLength: KSpace.x1)
                Text(min(node.updatedAt, .now.addingTimeInterval(-1)), format: .relative(presentation: .numeric, unitsStyle: .narrow))
                    .kLineStyle(9.5)
                    .foregroundStyle(theme.muted)
                    .lineLimit(1)
                    .fixedSize()
            }
            if !node.excerpt.isEmpty {
                Text(node.excerpt)
                    .font(KFont.ui(12))
                    .foregroundStyle(theme.muted)
                    .lineLimit(2)
            }
        }
    }
}

// MARK: - Welcome

struct WelcomeView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(spacing: KSpace.x6) {
            KnodeMark()
                .foregroundStyle(theme.mark)
                .frame(height: 48)
            VStack(spacing: KSpace.x2) {
                Text("Everything you know,").kBlockStyle(34).foregroundStyle(theme.fg)
                Text("in one file.").kBlockStyle(34).foregroundStyle(theme.mark)
            }
            .multilineTextAlignment(.center)
            Text("Your mail, messages, notes, meetings and AI chats, so the AIs you allow can find answers in them.")
                .font(KFont.ui(15))
                .foregroundStyle(theme.muted)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 460)
            WelcomeActions()
            if !model.recentSpaceURLs.isEmpty {
                RecentSpacesList().padding(.top, KSpace.x4)
            }
        }
        .padding(KSpace.x10)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(KGround())
        .background(theme.bg)
    }
}

/// The buttons of the welcome screen: in a row when the window is wide enough, else one under
/// the other, so every label shows whole.
struct WelcomeActions: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: KSpace.x2) { buttons }
            VStack(spacing: KSpace.x2) { buttons }
        }
    }

    @ViewBuilder private var buttons: some View {
        KButton(String(localized: "Get started"), icon: .add, kind: .primary, size: .large) { model.sheet = .onboarding }
            .fixedSize()
        KButton(String(localized: "Open space"), icon: .folder, size: .large) {
            if let url = SpacePanels.chooseSpace() { Task { await model.openSpace(at: url) } }
        }
        .fixedSize()
        if model.sidebarSpaces.contains(where: { !$0.isExample && !$0.isMissing }) {
            KButton(String(localized: "Connect your things"), icon: .connect, size: .large) { model.showConnectSources() }
                .fixedSize()
        }
        KButton(String(localized: "Try the example space"), icon: .knode, kind: .ghost, size: .large) {
            Task { await model.openExampleSpace() }
        }
        .fixedSize()
    }
}

/// The spaces opened most recently, one click to open again.
struct RecentSpacesList: View {
    @Environment(AppModel.self) private var model
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            KSectionLabel(String(localized: "Recent"))
            ForEach(model.recentSpaceURLs.prefix(5), id: \.self) { url in
                Button {
                    Task { await model.openSpace(at: url) }
                } label: {
                    HStack(spacing: KSpace.x2) {
                        KIcon(.knode, size: .xs)
                        Text(url.deletingPathExtension().lastPathComponent).font(KFont.ui(14, .medium))
                    }
                }
                .buttonStyle(KLinkButtonStyle(muted: true))
                .kTooltip(url.path(percentEncoded: false))
            }
        }
        .frame(width: 300, alignment: .leading)
    }
}

/// Paper in light mode, ink in dark mode.
struct PaperBackground: View {
    @Environment(\.kTheme) private var theme

    var body: some View {
        theme.bg.ignoresSafeArea()
    }
}

// MARK: - Projects

/// The projects of the space, one level at a time: the top-level projects, or the projects and
/// notes inside the selected one, with a way back up.
private struct ProjectList: View {
    @Environment(AppModel.self) private var model
    @Environment(\.kTheme) private var theme

    var body: some View {
        KScrollView {
            LazyVStack(spacing: 2) {
                if let project = model.selectedProject {
                    KRow(action: { Task { await model.selectProject(parent(of: project)?.id) } }) {
                        KIcon(.back, size: .xs, color: theme.muted)
                        Text(parent(of: project)?.title ?? String(localized: "Projects"))
                            .font(KFont.ui(12, .medium))
                            .foregroundStyle(theme.muted)
                            .lineLimit(1)
                        Spacer(minLength: 0)
                    }
                    .accessibilityLabel("Back to \(parent(of: project)?.title ?? "projects")")
                    ForEach(children(of: project.id)) { child in
                        ProjectRow(project: child)
                    }
                    ForEach(model.projectNotes) { node in
                        KRow(isSelected: model.selectedNodeID == node.id, action: { model.selectedNodeID = node.id }) {
                            NodeRow(node: node)
                        }
                        .kContextMenu { noteMenuEntries(node.id, model: model) }
                        .draggable(node.id)
                    }
                } else {
                    ForEach(children(of: nil)) { project in
                        ProjectRow(project: project)
                    }
                }
            }
            .padding(.horizontal, KSpace.x2)
            .padding(.bottom, KSpace.x2)
        }
    }

    private func parent(of project: ProjectSummary) -> ProjectSummary? {
        project.parent.flatMap { id in model.projects.first { $0.id == id } }
    }

    /// The projects directly inside `parent`, or the top-level ones for `nil`; a project whose
    /// parent is not a project of the space is top-level.
    private func children(of parent: Node.ID?) -> [ProjectSummary] {
        let known = Set(model.projects.map(\.id))
        return model.projects.filter { project in
            let up = project.parent.flatMap { known.contains($0) ? $0 : nil }
            return up == parent
        }
    }
}

/// A project in the sidebar: its name, and how many notes and projects are inside.
private struct ProjectRow: View {
    let project: ProjectSummary
    @Environment(AppModel.self) private var model
    @Environment(\.kTheme) private var theme

    var body: some View {
        KRow(isSelected: model.selectedProjectID == project.id, action: { Task { await model.selectProject(project.id) } }) {
            KIcon(.folder, size: .xs, color: theme.mark)
            Text(project.title)
                .font(KFont.ui(13, .semibold))
                .foregroundStyle(theme.fg)
                .lineLimit(1)
            Spacer(minLength: KSpace.x1)
            Text("\(project.notes)")
                .font(KFont.mono(11))
                .foregroundStyle(theme.muted)
            if project.projects > 0 {
                KIcon(.forward, size: .xs, color: theme.muted)
            }
        }
        .kContextMenu { projectMenuEntries(project, model: model) }
        .accessibilityElement(children: .combine)
        .accessibilityLabel([project.title, String(localized: "\(project.notes) notes"), project.projects > 0 ? String(localized: "\(project.projects) projects inside") : nil].compactMap(\.self).joined(separator: ", "))
    }
}

/// A project's page: what it is, the projects inside it and its most recent notes.
private struct ProjectPage: View {
    let project: ProjectSummary
    @Environment(AppModel.self) private var model
    @Environment(\.kTheme) private var theme
    @State private var summary = ""

    var body: some View {
        KScrollView {
            VStack(alignment: .leading, spacing: KSpace.x6) {
                VStack(alignment: .leading, spacing: KSpace.x3) {
                    if let parent {
                        Button(parent.title) { Task { await model.selectProject(parent.id) } }
                            .buttonStyle(KLinkButtonStyle())
                    }
                    Text(project.title).kBlockStyle(30).foregroundStyle(theme.fg)
                    HStack(spacing: KSpace.x2) {
                        KChip(String(localized: "\(project.notes) notes"), icon: .note)
                        if project.projects > 0 {
                            KChip(String(localized: "\(project.projects) projects"), icon: .folder)
                        }
                        Spacer(minLength: 0)
                        KButton(String(localized: "Edit description"), icon: .edit, kind: .secondary, size: .small) {
                            model.selectedNodeID = project.id
                        }
                        KMenuButton(style: .secondary) {
                            Array(projectMenuEntries(project, model: model).dropFirst(2))
                        } label: {
                            KIcon(.more, size: .sm)
                        }
                        .accessibilityLabel("More for \(project.title)")
                    }
                    if !summary.isEmpty {
                        Text(summary)
                            .font(KFont.ui(14))
                            .foregroundStyle(theme.muted)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }

                if !inside.isEmpty {
                    VStack(alignment: .leading, spacing: KSpace.x2) {
                        KSectionLabel(String(localized: "Projects inside"))
                        LazyVGrid(columns: [GridItem(.adaptive(minimum: 180), spacing: KSpace.x2)], spacing: KSpace.x2) {
                            ForEach(inside) { child in
                                Button { Task { await model.selectProject(child.id) } } label: {
                                    KCard(padding: KSpace.x3) {
                                        HStack(spacing: KSpace.x2) {
                                            KIcon(.folder, size: .xs, color: theme.mark)
                                            Text(child.title).font(KFont.ui(13, .semibold)).foregroundStyle(theme.fg).lineLimit(1)
                                            Spacer(minLength: 0)
                                            Text("\(child.notes)").font(KFont.mono(11)).foregroundStyle(theme.muted)
                                        }
                                    }
                                }
                                .buttonStyle(KPlainButtonStyle())
                            }
                        }
                    }
                }

                VStack(alignment: .leading, spacing: KSpace.x2) {
                    KSectionLabel(String(localized: "Recent notes"))
                    if model.projectNotes.isEmpty {
                        Text("No notes are part of this project yet.")
                            .font(KFont.ui(13))
                            .foregroundStyle(theme.muted)
                    } else {
                        ForEach(model.projectNotes.prefix(12)) { node in
                            KRow(action: { model.selectedNodeID = node.id }) {
                                NodeRow(node: node)
                            }
                        }
                    }
                }
            }
            .padding(KSpace.x8)
            .frame(maxWidth: 760, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .task(id: project.id) {
            summary = Self.summary(of: await model.body(of: project.id))
        }
    }

    private var parent: ProjectSummary? {
        project.parent.flatMap { id in model.projects.first { $0.id == id } }
    }

    private var inside: [ProjectSummary] {
        model.projects.filter { $0.parent == project.id }
    }

    /// The first paragraph of the project's own text, after its title heading.
    static func summary(of body: String) -> String {
        CrossReference.hidden(in: body).components(separatedBy: "\n\n")
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .first { !$0.isEmpty && !$0.hasPrefix("#") } ?? ""
    }
}
