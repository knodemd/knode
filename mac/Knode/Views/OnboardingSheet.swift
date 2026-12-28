import AppKit
import KnodeCore
import SwiftUI
import protocol SwiftUI.View

/// The tutorial edits a core-generated proposal; all import/archive validation stays in Rust.
private struct ReviewRow: Identifiable {
    var section: String
    var index: Int
    var id: String { "\(section):\(index)" }
}
/// The conversations onboarding would bring in, listed before anything is written.
private struct SessionsPreview: Decodable {
    var projects: [String: [Session]]
    var total: Int
    var secrets: Int
    struct Session: Decodable { var agent: String; var session: String; var title: String; var messages: Int; var secrets: Int }
}
/// What bringing conversations into the new space did.
private struct BroughtSessions: Decodable {
    var brought: Int
    var projects: [String: Int]
    var redacted: Int
}
private struct ImportResult: Decodable {
    var destination: String
    var contexts: [String: String]
    var unresolved: [String: [String]]
    /// Links to documents left out in review: expected, shown as a count.
    var leftOut: [String: [String]]?
    var report: Report
    var plan: ImportPlan
    var conversations: BroughtSessions?
    var conversationsError: String?
    struct Report: Decodable {
        var attachments: [String]
        var attached: [String]
        var unlinked: [Skipped]
    }
    struct Skipped: Decodable { var path: String; var reason: String }
    enum CodingKeys: String, CodingKey { case destination, contexts, unresolved, plan, conversations; case leftOut = "left_out"; case report = "import"; case conversationsError = "conversations_error" }
}

struct OnboardingSheet: View {
    private let existing: URL?
    private let run: @MainActor ([String]) async throws -> String
    /// - Parameter run: runs `knode` with these arguments and returns what it printed.
    init(existing: URL? = nil, run: @escaping @MainActor ([String]) async throws -> String = KnodeCommand.runWithShellPath) {
        self.existing = existing
        self.run = run
        _checks = State(initialValue: AgentChecks(refusal: ConnectAgentsModel.refusalHere, run: run))
    }
    @Environment(AppModel.self) private var model
    @Environment(\.kTheme) private var theme
    @State private var step = 0
    /// Whether an agent does the import, the default, or the person does it in this sheet.
    @State private var byAgent = true
    @State private var agentPrompt: String?
    @State private var mode = "vault"
    /// The folders to bring in, all into the one new space.
    @State private var sources: [URL] = []
    /// Where the folder of each project already goes, for the plan as it is now.
    @State private var destinations: [ProjectDestination] = []
    /// The suggested name before a source is chosen, and for an empty start.
    static let defaultName = String(localized: "Imported memory")
    @State private var name = OnboardingSheet.defaultName
    @State private var destinationFolder: URL?
    @State private var plan = ImportPlan()
    @State private var result: ImportResult?
    @State private var busy = false
    @State private var error: String?
    @State private var acknowledged = false
    /// Whether to bring the agent conversations held in the source's project folders. Off
    /// until the person turns it on, after seeing which ones would come.
    @State private var bringsSessions = false
    /// The conversations that would be brought in, for the plan as it is now.
    @State private var sessionsPreview: SessionsPreview?
    @State private var connected = false
    @State private var workingFolder: URL?
    @State private var instructions: InstructionsPreview?
    @State private var instructionsAgent = ConnectableAgent.codex
    /// Whether Codex reaches the new space, checked after connecting it.
    @State private var checks: AgentChecks
    @State private var archive: URL?
    @State private var confirmArchive = false
    @State private var recoveryNote: String?
    @State private var documentFilter = ""

    private var command: KnodeCommand {
        KnodeCommand(executable: Bundle.main.bundleURL.appending(path: "Contents/Helpers/knode"))
    }
    private var destination: URL {
        (destinationFolder ?? model.settings.spacesFolder)
            .appending(path: KnodeCore.packageName(name: name))
    }
    private var included: Int { plan.documents.filter(\.include).count }
    private var matchingDocuments: [Int] {
        plan.documents.indices.filter { documentFilter.isEmpty || plan.documents[$0].path.localizedCaseInsensitiveContains(documentFilter) }
    }

    var body: some View {
        KSheetSurface(width: 760) {
            KSheetTitle(kicker: String(localized: "Get started"), title: step == 0 ? String(localized: "Bring in what you know") : step == 1 ? String(localized: "Check what comes in") : String(localized: "Your memory is ready"), close: { if !busy { model.sheet = nil } })
            if step > 0 || !byAgent {
                KStepsBar(steps: [String(localized: "Choose"), String(localized: "Check"), String(localized: "Ready")], current: step)
            }
            // One scroll for each step, so each starts at its top.
            if step == 0 { KSheetScroll { startingPoint } }
            if step == 1 { KSheetScroll { review } }
            if step < 2 { footer }
            if step == 2 {
                KSheetScroll { completion }
                if let result {
                    HStack {
                        Spacer()
                        KButton(String(localized: "Open my memory"), icon: .folder, kind: .primary) {
                            Task {
                                let url = URL(filePath: result.destination, directoryHint: .isDirectory)
                                await model.openSpace(at: url)
                                if model.defaultSpaceURL == nil { model.setDefaultSpace(url) }
                                model.sheet = nil
                            }
                        }
                    }
                }
            }
            if let error { KErrorText(error).textSelection(.enabled) }
            if busy { HStack { KSpinner(); Text("Working locally…").font(KFont.ui(12)) } }
        }
        .knodeTheme()
        .disabled(busy)
        .task {
            if let existing {
                await perform {
                    let text = try await command.run(["onboard", "inspect", "--target", existing.path(percentEncoded: false)])
                    let loaded = try JSONDecoder().decode(ImportResult.self, from: Data(text.utf8))
                    result = loaded; plan = loaded.plan; mode = loaded.plan.mode
                    sources = loaded.plan.folders
                    step = 2
                }
            }
        }
    }

    /// The buttons of the first two steps, below what scrolls.
    @ViewBuilder private var footer: some View {
        if step == 1 {
            HStack {
                KButton(String(localized: "Back")) { step = 0; acknowledged = false }
                Spacer()
                KButton(String(localized: "Create my memory"), icon: .add, kind: .primary) { Task { await createCopy() } }
                    .disabled(!acknowledged || name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || plan.groups.isEmpty || (mode == "vault" && included == 0) || (bringsSessions && sessionsPreview == nil))
            }
        } else if byAgent {
            HStack(spacing: KSpace.x3) {
                KPoints([.init(.copy, String(localized: "Knode keeps a copy")), .init(.private, String(localized: "It asks before changing a file"))])
                KButton(String(localized: "Done"), kind: .primary) { model.sheet = nil }.fixedSize()
            }
        } else {
            HStack {
                KButton(String(localized: "Not now")) { model.sheet = nil }
                Spacer()
                KButton(String(localized: "Continue"), icon: .forward, kind: .primary) { Task { await analyze() } }
                    .disabled(mode != "empty" && sources.isEmpty)
            }
        }
    }

    private var startingPoint: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KChoices {
                KChoiceCard(symbol: .glyph(.chat), title: String(localized: "Let your AI do it"),
                            detail: String(localized: "It finds your notes and asks you only what it can’t decide."),
                            badge: String(localized: "Recommended"), isSelected: byAgent) { byAgent = true }
                KChoiceCard(symbol: .glyph(.select), title: String(localized: "Do it yourself"),
                            detail: String(localized: "Choose the folders and check every note."), isSelected: !byAgent) { byAgent = false }
            }
            if byAgent { agentStart } else { manualStart }
        }
    }

    /// The agent reads the guide that comes with Knode (`knode onboard guide`), decides what needs
    /// judgment with the person and runs the same commands this sheet runs.
    private var agentStart: some View {
        VStack(alignment: .leading, spacing: 0) {
            KStep(1, String(localized: "Connect your AIs")) {
                ConnectAgentsPanel(run: run)
            }
            KStep(2, String(localized: "Where are your notes?"), detail: String(localized: "Optional. Without a folder, your AI asks you.")) {
                SourceFoldersField(sources: $sources, title: String(localized: "Where are your notes?"), message: String(localized: "Read only: your agent imports a copy into a separate space."))
                FoundVaultsView(sources: $sources, run: run)
            }
            KStep(3, String(localized: "Paste this in a new chat"), detail: String(localized: "In Claude Code, Codex or any AI that can run commands on this Mac."), isLast: true) {
                KCopyBox(text: agentPrompt, copyTitle: String(localized: "Copy prompt"))
                KMore(String(localized: "What your AI will do")) {
                    KExplanation(String(localized: "It looks at your folders and asks which notes are yours, which stay with their code and which projects keep their files."))
                    KExplanation(String(localized: "Then it imports them, connects itself and moves your instruction files to Knode. It shows you each change first."))
                }
            }
        }
        .task(id: sources) {
            agentPrompt = try? await command.run(["onboard", "prompt"] + ImportPlan.arguments(for: sources)).trimmingCharacters(in: .whitespacesAndNewlines)
        }
    }

    private var manualStart: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            VStack(alignment: .leading, spacing: KSpace.x3) {
                Text("What do you have today?").font(KFont.ui(14, .semibold))
                KChoices {
                    KChoiceCard(symbol: .source("obsidian"), title: String(localized: "Notes"),
                                detail: String(localized: "An Obsidian vault or a folder of Markdown."), isSelected: mode == "vault") { mode = "vault" }
                    KChoiceCard(symbol: .glyph(.code), title: String(localized: "Projects"),
                                detail: String(localized: "Folders you and your AIs work in."), isSelected: mode == "project") { mode = "project" }
                    KChoiceCard(symbol: .glyph(.add), title: String(localized: "Nothing yet"),
                                detail: String(localized: "Start with an empty space."), isSelected: mode == "empty") { mode = "empty" }
                }
            }
            if mode != "empty" {
                VStack(alignment: .leading, spacing: KSpace.x3) {
                    Text(mode == "vault" ? "Where are your notes?" : "Which projects?").font(KFont.ui(14, .semibold))
                    SourceFoldersField(sources: $sources, title: String(localized: "Choose your source"), message: String(localized: "Read only: Knode will import a copy into a separate space."))
                    if mode == "vault" { FoundVaultsView(sources: $sources, run: run) }
                    KMore(String(localized: "What Knode reads")) {
                        KExplanation(mode == "vault"
                            ? String(localized: "Your Markdown notes. Folder names become projects, and you can rename, merge or leave out any of them in the next step.")
                            : String(localized: "The Markdown documentation and the instruction files of your AIs. Code and build rules stay where they are."))
                    }
                }
            }
            KPoints([.init(.copy, String(localized: "Knode keeps a copy")), .init(.private, String(localized: "Your files never change")), .init(.undo, String(localized: "You can start again"))])
            if let recoveryNote { KExplanation(recoveryNote) }
            if let archive {
                KBanner(.info, title: String(localized: "Your previous copy is archived"), message: archive.lastPathComponent, actions: {
                    KButton(String(localized: "Open it"), icon: .folder, size: .small) { Task { await model.openSpace(at: archive); model.sheet = nil } }
                })
                .kTooltip(archive.path(percentEncoded: false))
            }
        }
    }

    private var review: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            HStack(spacing: KSpace.x3) {
                KStat(value: "\(included)", title: String(localized: "notes of \(plan.documents.count)"))
                KStat(value: "\(plan.groups.count)", title: Self.projects(plan.groups.count))
                KStat(value: "\(sources.count)", title: sources.count == 1 ? String(localized: "folder", comment: "Under the number 1") : String(localized: "folders", comment: "Under a number: how many folders"))
            }

            part(String(localized: "Your new space"), .knode) {
                HStack(spacing: KSpace.x2) {
                    KTextField(String(localized: "Space name"), text: $name)
                    KButton(String(localized: "Change place"), icon: .folder) {
                        if let folder = SpacePanels.chooseFolder(title: String(localized: "Choose destination"), message: String(localized: "Choose a location outside the source. Existing spaces are never overwritten.")) { destinationFolder = folder }
                    }
                }
                Text(destination.path(percentEncoded: false)).font(KFont.mono(11)).foregroundStyle(theme.muted).textSelection(.enabled).lineLimit(1).truncationMode(.middle)
            }

            if !plan.warningTexts.isEmpty {
                KBanner(.warning, title: String(localized: "\(plan.warningTexts.count) things to know"), message: plan.warningTexts.joined(separator: "\n"))
                    .textSelection(.enabled)
            }

            part(String(localized: "Projects"), .folder, detail: String(localized: "Two with the same name become one.")) {
                LazyVGrid(columns: [GridItem(.flexible(), spacing: KSpace.x2), GridItem(.flexible(), spacing: KSpace.x2)], spacing: KSpace.x2) {
                    ForEach(plan.groups.indices.map { ReviewRow(section: "group", index: $0) }) { row in
                        KTextField(String(localized: "Project name"), text: $plan.groups[row.index].name, icon: .folder)
                    }
                }
                KButton(String(localized: "Add project"), icon: .add, size: .small) { plan.groups.append(ImportGroup(id: UUID().uuidString, name: String(localized: "New project"))) }
                if !destinations.isEmpty {
                    if destinations.contains(where: \.isAmbiguous) {
                        ProjectDestinationsView(destinations: destinations, spaceName: name)
                    } else {
                        KMore(String(localized: "Where each project goes")) { ProjectDestinationsView(destinations: destinations, spaceName: name) }
                    }
                }
            }

            if !trackedRepositories.isEmpty {
                part(String(localized: "Documentation in your repositories"), .code, detail: String(localized: "Left out: it lives with its code. Turn on the ones with notes of yours.")) { repositoryDocuments }
            }

            if !plan.documents.isEmpty {
                part(String(localized: "Notes"), .note) {
                    bulkAssignment
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: KSpace.x2) {
                            ForEach(matchingDocuments.map { ReviewRow(section: "document", index: $0) }) { row in
                                let i = row.index
                                HStack {
                                    Toggle(isOn: $plan.documents[i].include) { Text(plan.documents[i].path).font(KFont.mono(11)).lineLimit(1).truncationMode(.middle) }
                                        .toggleStyle(KCheckboxStyle())
                                    Spacer()
                                    KDropdown(selection: $plan.documents[i].project, options: plan.groups.map { KOption($0.id, $0.name) }, size: .small).frame(width: 170)
                                }
                            }
                        }
                    }
                    .frame(maxHeight: 220)
                }
            }

            if mode != "empty" {
                part(String(localized: "Past chats with your AIs"), .chat) {
                    KSettingToggle(String(localized: "Bring them too"), detail: String(localized: "What you talked about in these folders with Claude Code, Codex and others, each in its project."), isOn: $bringsSessions)
                        .onChange(of: bringsSessions) { _, on in
                            sessionsPreview = nil
                            if on { Task { await previewSessions() } }
                        }
                    if bringsSessions, let sessionsPreview { sessionsSummary(sessionsPreview) }
                }
            }
            Toggle("It looks right. Create a copy, keep my files as they are, and don’t save new chats yet.", isOn: $acknowledged)
                .toggleStyle(KCheckboxStyle())
                .font(KFont.ui(13, .medium))
        }
        .onChange(of: plan) { _, _ in
            // The projects kept decide which conversations come: list them again.
            sessionsPreview = nil
            if bringsSessions { Task { await previewSessions() } }
        }
        .task(id: plan) {
            // Not on every key typed in a project's name.
            try? await Task.sleep(for: .milliseconds(400))
            guard !Task.isCancelled else { return }
            await loadDestinations()
        }
    }

    private static func projects(_ count: Int) -> String {
        count == 1 ? String(localized: "project", comment: "Under the number 1") : String(localized: "projects", comment: "Under a number: how many projects")
    }

    /// One part of a step: its icon and name over its card.
    private func part(_ title: String, _ glyph: KGlyph, detail: String? = nil, @ViewBuilder content: () -> some View) -> some View {
        KCard(padding: KSpace.x4) {
            VStack(alignment: .leading, spacing: KSpace.x3) {
                HStack(spacing: KSpace.x3) {
                    KTile(glyph, size: 28)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(title).font(KFont.ui(14, .semibold))
                        if let detail { KExplanation(detail) }
                    }
                }
                content()
            }
        }
    }

    private func sessionsSummary(_ preview: SessionsPreview) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            if preview.total == 0 {
                Text("No agent conversations were held in the projects you kept.").font(KFont.ui(11))
            } else {
                Text("\(preview.total) conversations will be brought in:").font(KFont.ui(11))
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 3) {
                        ForEach(preview.projects.keys.sorted(), id: \.self) { project in
                            let sessions = preview.projects[project, default: []]
                            Text("\(project): \(sessions.count)").font(KFont.ui(11))
                            ForEach(sessions, id: \.session) { session in
                                Text("  \(session.agent)  \(session.title)").font(KFont.mono(10)).lineLimit(1)
                            }
                        }
                    }
                }.frame(maxHeight: 80)
                if preview.secrets > 0 {
                    Text("\(preview.secrets) likely secrets (keys, tokens, passwords) will be replaced with [redacted]. Other sensitive text is kept as written.").font(KFont.ui(11))
                }
            }
        }
    }

    /// Repositories whose tracked documents start unchecked, with how many and how many are brought.
    private var trackedRepositories: [(name: String, total: Int, brought: Int)] {
        var counts: [String: (total: Int, brought: Int)] = [:]
        for document in plan.documents {
            guard let repository = document.repository else { continue }
            counts[repository, default: (0, 0)].total += 1
            if document.include { counts[repository, default: (0, 0)].brought += 1 }
        }
        return counts.keys.sorted().map { (name: $0, total: counts[$0]!.total, brought: counts[$0]!.brought) }
    }

    private var repositoryDocuments: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(trackedRepositories, id: \.name) { repository in
                Toggle(isOn: Binding(
                    get: { repository.brought == repository.total },
                    set: { on in
                        for index in plan.documents.indices where plan.documents[index].repository == repository.name {
                            plan.documents[index].include = on
                        }
                        acknowledged = false
                    }
                )) {
                    let documents = String(localized: "\(repository.total) documents")
                    if repository.brought > 0, repository.brought < repository.total {
                        Text(verbatim: "\(repository.name), \(documents), " + String(localized: "\(repository.brought) brought")).font(KFont.mono(11))
                    } else {
                        Text(verbatim: "\(repository.name), \(documents)").font(KFont.mono(11))
                    }
                }
                .toggleStyle(KCheckboxStyle())
            }
        }
    }

    private var bulkAssignment: some View {
        HStack(spacing: KSpace.x2) {
            KTextField(String(localized: "Find by folder or name"), text: $documentFilter, icon: .search, size: .small)
            if !documentFilter.isEmpty {
                Text("\(matchingDocuments.count) found").font(KFont.ui(12)).foregroundStyle(theme.muted).fixedSize()
                KMenuButton(style: .secondary) {
                    plan.groups.map { group in
                        .action(group.name, icon: .folder) {
                            for index in matchingDocuments { plan.documents[index].project = group.id }
                            acknowledged = false
                        }
                    }
                } label: { Text("Move all to…") }
                .disabled(matchingDocuments.isEmpty)
            }
        }
    }

    private var completion: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            if let result {
                HStack(spacing: KSpace.x3) {
                    KStat(value: "\(result.contexts.count)", title: Self.projects(result.contexts.count))
                    if let brought = result.conversations {
                        KStat(value: "\(brought.brought)", title: brought.brought == 1 ? String(localized: "chat brought in", comment: "Under the number 1") : String(localized: "chats brought in", comment: "Under a number: how many chats"))
                        if brought.redacted > 0 { KStat(value: "\(brought.redacted)", title: brought.redacted == 1 ? String(localized: "secret removed", comment: "Under the number 1") : String(localized: "secrets removed", comment: "Under a number: how many passwords and keys were taken out")) }
                    }
                }
                KWrap(spacing: KSpace.x2) {
                    ForEach(result.contexts.keys.sorted(), id: \.self) { KChip($0, icon: .folder) }
                }
                if let message = result.conversationsError {
                    KBanner(.error, title: String(localized: "The chats did not come in"), message: message, actions: {
                        KButton(String(localized: "Try again"), icon: .refresh, size: .small) { Task { await retrySessions() } }
                    })
                }
                leftToReview(result)

                VStack(alignment: .leading, spacing: 0) {
                    KStep(1, String(localized: "Connect Codex to it"), detail: String(localized: "It can read and write in this space. What it reads goes to its provider."), isDone: connected) {
                        KButton(connected ? String(localized: "Codex connected") : String(localized: "Connect Codex"), icon: connected ? .done : .connect) { Task { await connectCodex() } }.disabled(connected)
                        AgentCheckView(checks: checks, agent: "codex", title: ConnectableAgent.codex.title)
                        KMore(String(localized: "What changes")) {
                            KExplanation(String(localized: "It replaces Codex’s connection to Knode and keeps a private copy of the one before. Its other tools stay as they are."))
                            KExplanation(String(localized: "Nothing is sent now."))
                        }
                    }
                    KStep(2, String(localized: "Tell it to use Knode"), detail: String(localized: "Optional. Adds a few lines to the instructions of a folder you work in. You see them first."), isDone: instructions?.applied == true) {
                        HStack(spacing: KSpace.x2) {
                            KSegmented(selection: $instructionsAgent, options: InstructionsPreview.agents.map { KOption($0, $0.title) })
                                .fixedSize()
                                .disabled(busy)
                            KButton(String(localized: "Choose folder"), icon: .folder, size: .small) { Task { await previewInstructions() } }
                            if let instructions, workingFolder != nil {
                                KButton(instructions.applied ? String(localized: "Added") : String(localized: "Add these lines"), icon: instructions.applied ? .done : .add, kind: .primary, size: .small) { Task { await installInstructions() } }
                                    .disabled(instructions.applied || instructions.upToDate)
                            }
                        }
                        .onChange(of: instructionsAgent) { _, _ in
                            guard let workingFolder else { return }
                            Task { await loadInstructions(for: workingFolder) }
                        }
                        if let instructions { InstructionsPreviewView(preview: instructions) }
                    }
                    KStep(3, String(localized: "Try it"), detail: String(localized: "Ask this in a new chat."), isLast: true) {
                        KCopyBox(text: String(localized: "Find my project context in Knode. Tell me what is documented, what is unverified and what we should do next."))
                    }
                }
                startAgain
            }
        }
    }

    /// What the import could not follow or left as it was, folded: most people need none of it.
    @ViewBuilder private func leftToReview(_ result: ImportResult) -> some View {
        let leftOut = (result.leftOut ?? [:]).values.reduce(0) { $0 + $1.count }
        let unresolved = result.unresolved.keys.sorted()
        let count = unresolved.count + result.report.unlinked.count + result.report.attachments.count
        if count > 0 || leftOut > 0 {
            KMore(count > 0 ? String(localized: "\(count) things to look at") : String(localized: "Links to notes you left out")) {
                if leftOut > 0 { KExplanation(String(localized: "\(leftOut) links point to notes you left out. They stay as written.")) }
                if count > 0 {
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 5) {
                            ForEach(unresolved, id: \.self) { path in
                                Text("\(path): unresolved \(result.unresolved[path, default: []].joined(separator: ", "))").font(KFont.mono(11))
                            }
                            ForEach(Array(result.report.unlinked.enumerated()), id: \.offset) { _, item in
                                Text("\(item.path): \(item.reason)").font(KFont.mono(11))
                            }
                            ForEach(Array(result.report.attachments.prefix(30)), id: \.self) { path in Text("Not imported as an attachment: \(path)").font(KFont.mono(11)) }
                            if result.report.attachments.count > 30 {
                                Text("\(result.report.attachments.count) in all. The full list is in onboarding.json, in this space.").font(KFont.ui(11))
                            }
                        }
                    }
                    .frame(maxHeight: 110)
                }
            }
        }
    }

    @ViewBuilder private var startAgain: some View {
        if confirmArchive {
            KBanner(.warning, title: String(localized: "Archive it and start again?"),
                    message: String(localized: "Its notes stay in a copy you can open again. Your AIs lose access to this one."), actionsBelow: true) {
                HStack(spacing: KSpace.x2) {
                    KButton(String(localized: "Keep it"), size: .small) { confirmArchive = false }
                    KButton(String(localized: "Archive and start again"), kind: .destructive, size: .small) { Task { await archiveCopy() } }
                }
                KMore(String(localized: "What happens to Codex")) {
                    KExplanation(String(localized: "Its settings go back to how they were, unless you changed them since. Instructions you added stay, with their backups beside them."))
                }
            }
        } else {
            Button("Not what you expected? Start again") { confirmArchive = true }
                .buttonStyle(KLinkButtonStyle(muted: true))
                .font(KFont.ui(12))
        }
    }

    private func perform(_ action: () async throws -> Void) async {
        busy = true; error = nil
        defer { busy = false }
        do { try await action() } catch { self.error = error.localizedDescription }
    }
    private func analyze() async {
        await perform {
            let text = try await command.run(["onboard", "analyze", "--mode", mode] + (mode == "empty" ? [] : ImportPlan.arguments(for: sources)))
            plan = try JSONDecoder().decode(ImportPlan.self, from: Data(text.utf8))
            // Name the new space after its source, unless the person already typed a name or
            // there are several.
            if name == Self.defaultName, mode != "empty", sources.count == 1, let source = sources.first { name = source.lastPathComponent }
            acknowledged = false; step = 1
        }
    }
    /// Writes the plan as it is now to a temporary file for the CLI, which removes it after.
    private func withPlanFile<T>(_ body: (URL) async throws -> T) async throws -> T {
        let file = FileManager.default.temporaryDirectory.appending(path: "knode-plan-\(UUID().uuidString).json")
        defer { try? FileManager.default.removeItem(at: file) }
        try JSONEncoder().encode(plan).write(to: file, options: .atomic)
        return try await body(file)
    }
    /// A `knode` that cannot say leaves them out: nothing of the import depends on it.
    private func loadDestinations() async {
        guard mode != "empty", !plan.groups.isEmpty else { destinations = []; return }
        let text = try? await withPlanFile { file in
            try await command.run(["onboard", "destinations", "--plan", file.path(percentEncoded: false)])
        }
        guard !Task.isCancelled else { return }
        destinations = text.flatMap { try? JSONDecoder().decode([ProjectDestination].self, from: Data($0.utf8)) } ?? []
    }
    private func previewSessions() async {
        await perform {
            let text = try await withPlanFile { file in
                try await command.run(["onboard", "sessions", "--plan", file.path(percentEncoded: false)])
            }
            sessionsPreview = try JSONDecoder().decode(SessionsPreview.self, from: Data(text.utf8))
        }
    }
    private func retrySessions() async {
        guard let current = result else { return }
        await perform {
            let text = try await command.run(["onboard", "sessions", "--target", current.destination, "--apply"])
            result?.conversations = try JSONDecoder().decode(BroughtSessions.self, from: Data(text.utf8))
            result?.conversationsError = nil
        }
    }
    private func createCopy() async {
        await perform {
            let folder = destinationFolder ?? model.settings.spacesFolder
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            let text = try await withPlanFile { file in
                var args = ["onboard", "apply", "--plan", file.path(percentEncoded: false), "--destination", destination.path(percentEncoded: false), "--name", name]
                if bringsSessions, mode != "empty" { args.append("--sessions") }
                return try await command.run(args)
            }
            result = try JSONDecoder().decode(ImportResult.self, from: Data(text.utf8))
            connected = false; confirmArchive = false; step = 2
        }
    }
    private func connectCodex() async {
        guard let result else { return }
        await perform { try await command.run(["onboard", "connect-codex", "--target", result.destination]); connected = true }
        if connected { await checks.check("codex", space: URL(filePath: result.destination, directoryHint: .isDirectory)) }
    }
    private func previewInstructions() async {
        guard let folder = SpacePanels.chooseFolder(title: String(localized: "Choose working repository"), message: String(localized: "Preview instructions for a working repository. Installing is a separate file edit with a backup; a source vault cannot be selected.")) else { return }
        await loadInstructions(for: folder)
    }
    private func loadInstructions(for folder: URL) async {
        instructions = nil
        await perform {
            guard mode != "vault" || !plan.reads(folder) else { throw NSError(domain: "Knode", code: 1, userInfo: [NSLocalizedDescriptionKey: String(localized: "Choose a separate working folder so the source stays unchanged.")]) }
            instructions = try InstructionsPreview.decode(await command.run(InstructionsPreview.arguments(agent: instructionsAgent, project: folder, apply: false)))
            workingFolder = folder
        }
    }
    private func installInstructions() async {
        guard let workingFolder else { return }
        await perform {
            instructions = try InstructionsPreview.decode(await command.run(InstructionsPreview.arguments(agent: instructionsAgent, project: workingFolder, apply: true)))
        }
    }
    private func archiveCopy() async {
        guard let result else { return }
        await perform {
            let target = URL(filePath: result.destination, directoryHint: .isDirectory)
            try await model.prepareToArchiveImport(target)
            let text = try await command.run(["onboard", "archive", "--target", result.destination])
            let decoded = try JSONDecoder().decode([String: String].self, from: Data(text.utf8))
            if let path = decoded["archived"] { archive = URL(filePath: path, directoryHint: .isDirectory) }
            recoveryNote = decoded["codex_configuration"]
            self.result = nil; connected = false; confirmArchive = false; step = 0
        }
    }
}
