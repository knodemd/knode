import AppKit
import SwiftUI

/// The folders that feed a space and whether it captures, as a sheet: from the Space menu and the
/// space's context menu.
struct SpaceFoldersSheet: View {
    @Environment(AppModel.self) private var model
    let url: URL
    @State private var folders: SpaceFoldersModel?

    var body: some View {
        KSheetSurface(width: 580) {
            KSheetTitle(kicker: String(localized: "Folders and capture"), title: folders?.spaceName ?? url.deletingPathExtension().lastPathComponent, close: close)
            if let folders {
                KSheetScroll { SpaceFoldersForm(folders: folders) }
            } else {
                HStack { Spacer(); KSpinner(); Spacer() }.frame(minHeight: 200)
            }
            HStack {
                Spacer()
                Button(action: close) { HStack(spacing: 8) { KIcon(.done, size: .sm); Text("Done") } }
                    .buttonStyle(KButtonStyle(kind: .primary))
                    .keyboardShortcut(.defaultAction)
            }
        }
        .frame(minHeight: 460, alignment: .top)
        .knodeTheme()
        .task {
            folders = await model.foldersModel(at: url)
            if folders == nil { close() }
            await folders?.load()
        }
        .onDisappear { folders?.stop() }
    }

    private func close() {
        if model.sheet != nil { model.sheet = nil }
    }
}

/// Settings > Spaces: the folders, capture and storage of each space in the sidebar.
struct SpacesSettingsView: View {
    @Environment(AppModel.self) private var model
    @State private var selection: URL?
    @State private var folders: SpaceFoldersModel?
    @State private var storage: SpaceStorageModel?

    private var spaces: [SpaceItem] {
        model.sidebarSpaces.filter { !$0.isExample && !$0.isMissing }
    }

    var body: some View {
        Group {
            if spaces.isEmpty {
                KEmptyState(icon: .folder, title: String(localized: "No spaces"), message: String(localized: "Create or open a space to choose the folders that feed it."))
            } else {
                KSettingsPane {
                    KSettingRow(String(localized: "Space"), detail: String(localized: "Each one keeps its own chats, folders and files."), symbol: .glyph(.knode)) {
                        KDropdown(selection: $selection, options: spaces.map { item in
                            KOption(Optional(item.url), item.icon.map { "\($0) \(item.name)" } ?? item.name)
                        })
                        .frame(width: 220)
                    }
                    .padding(.horizontal, KSpace.x1)
                    if let folders, folders.spaceID == model.space(at: selection ?? URL(filePath: "/"))?.id {
                        SpaceFoldersForm(folders: folders)
                        if let sync = model.sync, let selection {
                            SpaceSyncForm(sync: sync, space: selection, name: folders.spaceName)
                        }
                        if let storage, storage.spaceID == folders.spaceID {
                            SpaceStorageSection(model: storage)
                        }
                    } else {
                        HStack { Spacer(); KSpinner(); Spacer() }.frame(minHeight: 200)
                    }
                }
            }
        }
        .task(id: selection) {
            if selection == nil { selection = model.selectedSpaceURL.flatMap { url in spaces.first { $0.url == url }?.url } ?? spaces.first?.url }
            guard let selection else { return }
            folders?.stop()
            folders = await model.foldersModel(at: selection)
            await folders?.load()
            storage = await model.storageModel(at: selection)
        }
        .onDisappear { folders?.stop() }
    }
}

/// What the Folders and Capture screen shows: capture into the space, its folders, and how
/// routing works.
struct SpaceFoldersForm: View {
    @Bindable var folders: SpaceFoldersModel
    @Environment(\.kOverlays) private var overlays

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x6) {
            KSettingsSection(String(localized: "Capture")) {
                KFlow([
                    .init([.agent("claude-code"), .agent("codex")], String(localized: "You talk with an AI")),
                    .init(.folder, String(localized: "In a folder of this space")),
                    .init(.knode, String(localized: "The chat is kept here"), isFilled: folders.captures),
                ])
                KHairline()
                KSettingToggle(String(localized: "Keep my chats with AIs in this space"),
                               detail: folders.captureAsks
                                   ? String(localized: "Off, because you share this space. On, the others can read your new chats.")
                                   : folders.captures && folders.isShared
                                   ? String(localized: "The other people in \(folders.spaceName) can read them.")
                                   : folders.captureWaits
                                   ? String(localized: "Waiting for your first folder or note. Turn it on to start now.")
                                   : folders.captures ? String(localized: "Saved by themselves, on this Mac.") : String(localized: "Off. No chat is saved here."),
                               isOn: Binding(get: { folders.captures }, set: { on in Task { await folders.setCaptureEnabled(on) } }))
                    .disabled(!folders.isLoaded || folders.isBusy)
                KMore(String(localized: "Where each chat goes")) { RoutingExplanation() }
            }

            KSettingsSection(String(localized: "Folders")) {
                AddFolderMenu { kind, url, agent in
                    if kind == .project {
                        confirmProject(at: url)
                    } else {
                        Task { await folders.addFolder(kind, at: url, agent: agent) }
                    }
                }
                .disabled(!folders.isLoaded || folders.isBusy)
            } content: {
                if folders.isLoaded, folders.folders.isEmpty {
                    KDropZone(title: String(localized: "Drop a project folder here, or choose one"), detail: String(localized: "Its chats come to this space, in a project of the same name."), takesSeveral: false) {
                        if let url = SpacePanels.chooseFolder(title: String(localized: "Add a Folder"), message: String(localized: "Agent conversations held in this folder, or in any folder inside it, are captured into this space.")) { confirmProject(at: url) }
                    } drop: { urls in if let first = urls.first { confirmProject(at: first) } }
                    .disabled(folders.isBusy)
                }
                if let notice = folders.notice {
                    KExplanation(notice, size: 13)
                }
                ForEach(Array(folders.folders.enumerated()), id: \.element.id) { offset, folder in
                    if offset > 0 { KHairline() }
                    FolderRow(folder: folder, spaceName: folders.spaceName, spaceCaptures: folders.captureEnabled, overlaps: folders.overlapMessages(for: folder), isBusy: folders.isBusy, setCapture: { on in
                        Task { await folders.setCapture(on, for: folder) }
                    }, remove: { confirmRemove(folder) })
                }
            }

            if let space = folders.spaceURL {
                ProjectChecksSection(space: space, folders: folders.folders)
            }

            KSettingsSection(String(localized: "Try it with an AI")) {
                VStack(alignment: .leading, spacing: 0) {
                    KStep(1, String(localized: "Let it in"), detail: String(localized: "In Agents and access, give it this space."))
                    KStep(2, String(localized: "Ask it to save a decision"), detail: String(localized: "In a project folder: “Save this decision in Knode.”"))
                    KStep(3, String(localized: "Ask for it in a new chat"), detail: String(localized: "“What did we decide, and what comes next?”"), isLast: true)
                }
            }
            if let error = folders.errorMessage {
                KErrorText(error)
            }
        }
    }

    private func confirmProject(at url: URL) {
        overlays?.addingProject = PendingProject(
            url: url, spaceName: folders.spaceName, spaceCaptureEnabled: folders.captureEnabled,
            overlaps: { [folders] capture in try await folders.overlapsWhenAdding(url, capture: capture) }
        ) { [folders] capture in Task { await folders.addFolder(.project, at: url, capture: capture) } }
    }

    private func confirmRemove(_ folder: SpaceFolder) {
        overlays?.confirmation = KConfirmation(
            title: String(localized: "Remove \(FolderRow.displayPath(folder))?"),
            message: Self.removeMessage(for: folder),
            confirmTitle: String(localized: "Remove folder"),
            isDestructive: true
        ) { [folders] in Task { await folders.remove(folder) } }
    }
}

extension SpaceFoldersForm {
    /// What removing a folder keeps: everything captured or imported, and a project folder's project.
    static func removeMessage(for folder: SpaceFolder) -> String {
        let kept = String(localized: "Nothing new comes from it. What already came in stays.")
        guard let project = folder.project else { return kept }
        return kept + " " + String(localized: "The project \u{201C}\(project.title)\u{201D} and its notes stay.")
    }
}

/// How captured conversations find their space, in two sentences (specification, section 15.5).
struct RoutingExplanation: View {
    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            KExplanation(String(localized: "In a project folder: to every space that has that folder."))
            KExplanation(String(localized: "Anywhere else: to the space for agents."))
            KExplanation(String(localized: "In a folder with capture off: nowhere."))
        }
    }
}

/// One folder: what it is, where, whether it is on this Mac, and capture on or off.
struct FolderRow: View {
    let folder: SpaceFolder
    /// The space the folder feeds: where a project folder's conversations go.
    var spaceName: String
    /// Whether that space keeps captured conversations.
    var spaceCaptures = true
    /// What the core says about each project folder this one overlaps.
    var overlaps: [String] = []
    let isBusy: Bool
    let setCapture: (Bool) -> Void
    let remove: () -> Void
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            row
            ForEach(overlaps, id: \.self) { message in
                KWarningText(message).padding(.leading, 30 + KSpace.x3)
            }
        }
        .accessibilityElement(children: .contain)
    }

    private var row: some View {
        HStack(alignment: .center, spacing: KSpace.x3) {
            KTile(folder.knownKind == .agent && folder.agent != nil ? .agent(folder.agent ?? "") : .glyph(Self.glyph(folder.knownKind)), size: 30)
            VStack(alignment: .leading, spacing: 3) {
                Text(URL(filePath: folder.path).lastPathComponent).font(KFont.ui(13, .semibold)).lineLimit(1)
                Text(Self.displayPath(folder))
                    .font(KFont.mono(11))
                    .foregroundStyle(theme.muted)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .kTooltip(folder.localURL?.path(percentEncoded: false) ?? folder.path)
                HStack(spacing: 6) {
                    Text(kindLabel).font(KFont.ui(12)).foregroundStyle(theme.muted).lineLimit(2)
                    if folder.isMissing {
                        KChip(String(localized: "Not on this Mac"), icon: .warning)
                            .fixedSize()
                            .kTooltip(String(localized: "The folder is kept and skipped until it exists here."))
                    }
                }
            }
            Spacer(minLength: KSpace.x2)
            if folder.knownKind != nil {
                Toggle(isOn: Binding(get: { folder.capture }, set: { setCapture($0) })) { EmptyView() }
                    .toggleStyle(KToggleStyle())
                    .fixedSize()
                    .accessibilityLabel(captureLabel)
                    .kTooltip(captureLabel)
                    .disabled(isBusy)
            }
            KIconButton(.delete, title: String(localized: "Remove this folder from the space"), size: .small, action: remove)
                .disabled(isBusy)
        }
    }

    private var kindLabel: String {
        switch folder.knownKind {
        case .project where !folder.capture: String(localized: "\(projectName), capture off: nothing of it is kept")
        case .project where spaceCaptures: String(localized: "\(projectName), captured into \(spaceName)")
        case .project: String(localized: "\(projectName), goes to \(spaceName), where capture is off")
        case .notes: folder.capture ? String(localized: "Notes") : String(localized: "Notes, not read")
        case .agent:
            folder.capture ? String(localized: "Sessions of \(folder.agent.map(CaptureAgent.name(of:)) ?? String(localized: "an agent"))")
                : String(localized: "Sessions of \(folder.agent.map(CaptureAgent.name(of:)) ?? String(localized: "an agent")), not read")
        case nil: String(localized: "\(folder.kind.capitalized) folder, from a newer version of Knode")
        }
    }

    /// The project a project folder holds, by name, when the space has it.
    private var projectName: String {
        folder.project.map { String(localized: "Project \u{201C}\($0.title)\u{201D}") } ?? String(localized: "Project")
    }

    private var captureLabel: String {
        folder.knownKind == .project ? String(localized: "Capture conversations held in this project") : String(localized: "Read this folder")
    }

    static func glyph(_ kind: SpaceFolder.Kind?) -> KGlyph {
        switch kind {
        case .project: .code
        case .notes: .note
        case .agent: .chat
        case nil: .folder
        }
    }

    /// The path as the space records it, `~/...` inside the home folder.
    static func displayPath(_ folder: SpaceFolder) -> String {
        folder.path
    }
}

/// Adds a project, notes or agent folder, chosen with an open panel.
struct AddFolderMenu: View {
    let add: (SpaceFolder.Kind, URL, String?) -> Void

    var body: some View {
        KMenuButton(style: .secondary) {
            var entries: [KMenuEntry] = [
                .action(String(localized: "Project folder"), icon: FolderRow.glyph(.project)) {
                    choose(.project, message: String(localized: "Agent conversations held in this folder, or in any folder inside it, are captured into this space."))
                },
                .action(String(localized: "Notes folder"), icon: FolderRow.glyph(.notes)) {
                    choose(.notes, message: String(localized: "A folder of Markdown notes for this space."))
                },
                .divider,
                .section(String(localized: "Agent folder")),
            ]
            for agent in CaptureAgent.all {
                entries.append(.action(agent.name, icon: FolderRow.glyph(.agent)) {
                    choose(.agent, agent: agent.id, message: String(localized: "A folder where \(agent.name) keeps its sessions, read by capture besides its usual folder."))
                })
            }
            return entries
        } label: {
            HStack(spacing: 6) { KIcon(.add, size: .sm); Text("Add folder") }
        }
        .fixedSize()
    }

    private func choose(_ kind: SpaceFolder.Kind, agent: String? = nil, message: String) {
        if let url = SpacePanels.chooseFolder(title: String(localized: "Add a Folder"), message: message) {
            add(kind, url, agent)
        }
    }
}


/// A project folder waiting for its capture choice before it is added.
struct PendingProject {
    let url: URL
    let spaceName: String
    let spaceCaptureEnabled: Bool
    /// What it would overlap in this space and the others, with its conversations captured or not,
    /// asked before adding it.
    let overlaps: @MainActor (Bool) async throws -> [FolderOverlap]
    let add: (Bool) -> Void
}

/// Confirms a project folder and its capture choice before adding it. Cancelling adds nothing.
struct AddProjectSheet: View {
    let project: PendingProject
    let close: () -> Void
    /// On by default, as for every folder (specification, section 15); the person can turn it off.
    @State private var capture = true
    @State private var overlaps: Result<[FolderOverlap], any Error>?

    var body: some View {
        KSheetSurface(width: 540) {
            KSheetTitle(kicker: String(localized: "Project folder"), title: String(localized: "Add to \(project.spaceName)"), close: close)
            KSettingRow(project.url.lastPathComponent, detail: project.url.path(percentEncoded: false), symbol: .glyph(.code)) { EmptyView() }
            KFlow([
                .init(.chat, String(localized: "Chats in this folder")),
                .init(.folder, SpaceFolder.projectName(for: project.url).map { String(localized: "Project \u{201C}\($0)\u{201D}") } ?? String(localized: "No project")),
                .init(.knode, project.spaceName, isFilled: capture && project.spaceCaptureEnabled),
            ])
            KSettingToggle(String(localized: "Keep the chats of this folder"),
                           detail: capture ? String(localized: "Also those of the folders inside it.") : String(localized: "Not in this space or any other. AIs can still save notes."), isOn: $capture)
            if !project.spaceCaptureEnabled, capture {
                KWarningText(String(localized: "\(project.spaceName) keeps no chats now. Turn it on in its settings."))
            }
            FolderOverlapsView(overlaps: overlaps, spaceName: project.spaceName)
            KMore(String(localized: "What happens to the folder")) {
                KExplanation(String(localized: "Knode does not move its files or import its notes."))
                KExplanation(Self.projectExplanation(for: project.url))
            }
            HStack {
                KButton(String(localized: "Cancel"), kind: .secondary, action: close)
                Spacer()
                KButton(String(localized: "Add project folder"), icon: .add, kind: .primary) {
                    close()
                    project.add(capture)
                }
                .keyboardShortcut(.defaultAction)
            }
        }
        .task(id: capture) {
            let found: Result<[FolderOverlap], any Error>
            do { found = .success(try await project.overlaps(capture)) } catch { found = .failure(error) }
            if !Task.isCancelled { overlaps = found }
        }
    }

    /// What adding the folder does to the projects of the space.
    static func projectExplanation(for url: URL) -> String {
        guard let name = SpaceFolder.projectName(for: url) else {
            return String(localized: "This folder has no name of its own, so no project is added for it.")
        }
        return String(localized: "It uses the project \u{201C}\(name)\u{201D}, or makes it. If another folder of that name has it, this one gets its own. Removing the folder keeps the project and its notes.")
    }
}
