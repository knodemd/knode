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
            KSheetTitle(kicker: "Folders and capture", title: folders?.spaceName ?? url.deletingPathExtension().lastPathComponent, close: close)
            if let folders {
                SpaceFoldersForm(folders: folders)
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
                KEmptyState(icon: .folder, title: "No spaces", message: "Create or open a space to choose the folders that feed it.")
            } else {
                KSettingsPane {
                    KSettingRow("Space", detail: "The folders that feed it, and whether it captures agent conversations.") {
                        KDropdown(selection: $selection, options: spaces.map { item in
                            KOption(Optional(item.url), item.icon.map { "\($0) \(item.name)" } ?? item.name)
                        })
                        .frame(width: 220)
                    }
                    .padding(.horizontal, KSpace.x1)
                    if let folders, folders.spaceID == model.space(at: selection ?? URL(filePath: "/"))?.id {
                        SpaceFoldersForm(folders: folders)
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
            KSettingsSection("Capture") {
                KSettingToggle("Capture agent conversations into this space",
                               detail: folders.captureWaits
                                   ? "Waiting until \(folders.spaceName) is set up. Turn it on to keep your conversations from now on, or add a folder or a note."
                                   : "Off, nothing captured is written to \(folders.spaceName), whatever its folders say.",
                               isOn: Binding(get: { folders.captures }, set: { on in Task { await folders.setCaptureEnabled(on) } }))
                    .disabled(!folders.isLoaded || folders.isBusy)
                KHairline()
                RoutingExplanation()
            }

            KSettingsSection("Folders") {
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
                    KExplanation("Add the folder where a project's files live, then repeat for your other projects. Each project folder adds the project of the same name to this space. Importing notes and connecting an agent are separate steps.", size: 13)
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

            KSettingsSection("Use a project with an agent") {
                KExplanation("Check the agent's access in Settings > Agents. Adding a project folder does not connect an agent, change the space it uses, or import the folder's notes. Every project in this space shares the space's access.")
                KExplanation("After connecting, ask the agent to save a project decision in Knode. Start a fresh session and ask it to retrieve that decision and the next action. Keep build and execution rules in your repository instructions.")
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
            title: "Remove \(FolderRow.displayPath(folder))?",
            message: Self.removeMessage(for: folder),
            confirmTitle: "Remove folder",
            isDestructive: true
        ) { [folders] in Task { await folders.remove(folder) } }
    }
}

extension SpaceFoldersForm {
    /// What removing a folder keeps: everything captured or imported, and a project folder's project.
    static func removeMessage(for folder: SpaceFolder) -> String {
        let kept = "The space stops being fed by it. Nothing already captured or imported from it is removed."
        guard let project = folder.project else { return kept }
        return kept + " The project \u{201C}\(project.title)\u{201D} and its notes stay."
    }
}

/// How captured conversations find their space, in two sentences (specification, section 15.5).
struct RoutingExplanation: View {
    var body: some View {
        KExplanation("A conversation an agent holds in a project folder is captured into every space that lists the folder with capture on; one held anywhere else goes to the space used for agents and capture. Turn capture off for a project and nothing of it is kept, in any space.")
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
                KWarningText(message).padding(.leading, 18 + KSpace.x3)
            }
        }
        .accessibilityElement(children: .contain)
    }

    private var row: some View {
        HStack(alignment: .center, spacing: KSpace.x3) {
            KIcon(Self.glyph(folder.knownKind), size: .sm, color: theme.muted)
                .frame(width: 18)
            VStack(alignment: .leading, spacing: 3) {
                Text(Self.displayPath(folder))
                    .font(KFont.mono(12))
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .kTooltip(folder.localURL?.path(percentEncoded: false) ?? folder.path)
                HStack(spacing: 6) {
                    Text(kindLabel).font(KFont.ui(12)).foregroundStyle(theme.muted).lineLimit(2)
                    if folder.isMissing {
                        KChip("Not on this Mac", icon: .warning)
                            .fixedSize()
                            .kTooltip("The folder is kept and skipped until it exists here.")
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
            KIconButton(.delete, title: "Remove this folder from the space", size: .small, action: remove)
                .disabled(isBusy)
        }
    }

    private var kindLabel: String {
        switch folder.knownKind {
        case .project: "\(projectName), \(!folder.capture ? "capture off: nothing of it is kept" : spaceCaptures ? "captured into \(spaceName)" : "goes to \(spaceName), where capture is off")"
        case .notes: folder.capture ? "Notes" : "Notes, not read"
        case .agent: "Sessions of \(folder.agent.map(CaptureAgent.name(of:)) ?? "an agent")\(folder.capture ? "" : ", not read")"
        case nil: "\(folder.kind.capitalized) folder, from a newer version of Knode"
        }
    }

    /// The project a project folder holds, by name, when the space has it.
    private var projectName: String {
        folder.project.map { "Project \u{201C}\($0.title)\u{201D}" } ?? "Project"
    }

    private var captureLabel: String {
        folder.knownKind == .project ? "Capture conversations held in this project" : "Read this folder"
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
                .action("Project folder", icon: FolderRow.glyph(.project)) {
                    choose(.project, message: "Agent conversations held in this folder, or in any folder inside it, are captured into this space.")
                },
                .action("Notes folder", icon: FolderRow.glyph(.notes)) {
                    choose(.notes, message: "A folder of Markdown notes for this space.")
                },
                .divider,
                .section("Agent folder"),
            ]
            for agent in CaptureAgent.all {
                entries.append(.action(agent.name, icon: FolderRow.glyph(.agent)) {
                    choose(.agent, agent: agent.id, message: "A folder where \(agent.name) keeps its sessions, read by capture besides its usual folder.")
                })
            }
            return entries
        } label: {
            HStack(spacing: 6) { KIcon(.add, size: .sm); Text("Add folder") }
        }
        .fixedSize()
    }

    private func choose(_ kind: SpaceFolder.Kind, agent: String? = nil, message: String) {
        if let url = SpacePanels.chooseFolder(title: "Add a Folder", message: message) {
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
            KSheetTitle(kicker: "Project folder", title: "Add to \(project.spaceName)", close: close)
            Text(project.url.path(percentEncoded: false)).font(KFont.mono(12)).textSelection(.enabled)
            KExplanation("The folder where this project's files live. Knode does not move its files or import its notes.")
            KExplanation(Self.projectExplanation(for: project.url))
            FolderOverlapsView(overlaps: overlaps, spaceName: project.spaceName)
            KToggle("Capture conversations held in this folder", isOn: $capture)
            KExplanation(capture
                ? "Conversations agents hold in this folder, or in any folder inside it, are captured into this space while capture is on for the space and for Knode Service."
                : "Nothing agents say in this folder is captured, in any space. Agents can still save notes through MCP when they can write to this space.")
            if !project.spaceCaptureEnabled {
                KExplanation("Capture is off for \(project.spaceName). Adding this folder does not turn it on.")
            }
            HStack {
                KButton("Cancel", kind: .secondary, action: close)
                Spacer()
                KButton("Add project folder", icon: .add, kind: .primary) {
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
            return "This folder has no name of its own, so no project is added for it."
        }
        return "Adds the project \u{201C}\(name)\u{201D} to this space, or uses the one of that name it already has. If another folder named \u{201C}\(name)\u{201D} holds that project, this one gets its own, named after its parent folder too. Removing the folder later keeps the project and its notes."
    }
}
