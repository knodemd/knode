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
    @State private var step = 0
    /// Whether an agent does the import, the default, or the person does it in this sheet.
    @State private var byAgent = true
    @State private var agentPrompt: String?
    @State private var copied = false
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
    @State private var bulkProject = ""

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
            KSheetTitle(kicker: step == 0 && byAgent ? String(localized: "Get started") : String(localized: "Get started, step \(step + 1) of 3"), title: step == 0 ? String(localized: "Bring your projects") : step == 1 ? String(localized: "Review your new memory") : String(localized: "Try your imported copy"), close: { if !busy { model.sheet = nil } })
            // One scroll for each step, so each starts at its top.
            if step == 0 { KSheetScroll { startingPoint } }
            if step == 1 { KSheetScroll { review } }
            if step < 2 { footer }
            if step == 2 {
                KSheetScroll { completion }
                if let result {
                    HStack {
                        Spacer()
                        KButton(String(localized: "Open imported space"), icon: .folder, kind: .primary) {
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
                KButton(String(localized: "Create imported copy"), icon: .add, kind: .primary) { Task { await createCopy() } }
                    .disabled(!acknowledged || name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || plan.groups.isEmpty || (mode == "vault" && included == 0) || (bringsSessions && sessionsPreview == nil))
            }
        } else if byAgent {
            HStack {
                KButton(String(localized: "Not now")) { model.sheet = nil }
                Spacer()
                KButton(copied ? String(localized: "Copied") : String(localized: "Copy prompt"), icon: copied ? .done : .copy, kind: .primary) {
                    guard let agentPrompt else { return }
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(agentPrompt, forType: .string)
                    copied = true
                }
                .disabled(agentPrompt == nil)
            }
        } else {
            HStack {
                KButton(String(localized: "Not now")) { model.sheet = nil }
                Spacer()
                KButton(String(localized: "Analyze locally"), icon: .search, kind: .primary) { Task { await analyze() } }
                    .disabled(mode != "empty" && sources.isEmpty)
            }
        }
    }

    private var startingPoint: some View {
        VStack(alignment: .leading, spacing: 14) {
            Picker("Who brings your notes in?", selection: $byAgent) {
                Text("Let your agent do it").tag(true)
                Text("Do it yourself").tag(false)
            }
            .pickerStyle(.segmented)
            if byAgent { agentStart } else { manualStart }
        }
    }

    /// The agent reads the guide that comes with Knode (`knode onboard guide`), decides what needs
    /// judgment with the person and runs the same commands this sheet runs.
    private var agentStart: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Connect your agents").font(KFont.ui(13, .semibold))
            ConnectAgentsPanel(run: run)
            KDivider()
            Text("Or bring your notes in from an agent session you already have open").font(KFont.ui(13, .semibold))
            KExplanation(String(localized: "Your agent reads a guide that comes with Knode, looks at your folders and asks you only what needs your judgment: which notes are yours, which stay with their code, which projects keep their files. Then it imports them, connects itself and moves your instruction files to Knode, showing you each change first. Your files are never changed: Knode imports a copy."))
            SourceFoldersField(sources: $sources, empty: String(localized: "No folder chosen: your agent will ask."), title: String(localized: "Where are your notes?"), message: String(localized: "Read only: your agent imports a copy into a separate space."))
            FoundVaultsView(sources: $sources, run: run)
            Text("Paste this into Claude Code, Codex or any agent that can run commands on this Mac:").font(KFont.ui(13))
            ScrollView {
                Text(agentPrompt ?? "…").font(KFont.mono(12)).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(height: 76)
        }
        .task(id: sources) {
            copied = false
            agentPrompt = try? await command.run(["onboard", "prompt"] + ImportPlan.arguments(for: sources)).trimmingCharacters(in: .whitespacesAndNewlines)
        }
    }

    private var manualStart: some View {
        VStack(alignment: .leading, spacing: 14) {
            KExplanation(String(localized: "Knode creates a separate copy. Your current notes, project files and Obsidian settings stay where they are. You can review the organization, archive the copy and start again."))
            Picker("How do you work today?", selection: $mode) {
                Text("Obsidian / Markdown memory").tag("vault")
                Text("A project with agents").tag("project")
                Text("Start from scratch").tag("empty")
            }
            .pickerStyle(.segmented)
            if mode != "empty" {
                KExplanation(mode == "vault" ? String(localized: "Choose your vault or notes folder, and add more if your notes are in several places. Folder names suggest projects; you can rename, merge, exclude or reassign notes before importing.") : String(localized: "Choose one or more project folders. Markdown documentation and agent instruction files provide its starting context. Code, build rules and your repository stay in place."))
                SourceFoldersField(sources: $sources, empty: String(localized: "No folder selected."), title: String(localized: "Choose your source"), message: String(localized: "Read only: Knode will import a copy into a separate space."))
                if mode == "vault" { FoundVaultsView(sources: $sources, run: run) }
            }
            if let recoveryNote { KExplanation(recoveryNote) }
            if let archive {
                KExplanation(String(localized: "Previous copy archived at \(archive.path(percentEncoded: false)). Its notes and edits remain recoverable with Open space."))
                KButton(String(localized: "Recover archived copy")) { Task { await model.openSpace(at: archive); model.sheet = nil } }
            }
        }
    }

    private var review: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("New space").font(KFont.ui(13))
                KTextField(String(localized: "Space name"), text: $name)
                KButton(String(localized: "Location"), icon: .folder, size: .small) {
                    if let folder = SpacePanels.chooseFolder(title: String(localized: "Choose destination"), message: String(localized: "Choose a location outside the source. Existing spaces are never overwritten.")) { destinationFolder = folder }
                }
            }
            Text(destination.path(percentEncoded: false)).font(KFont.mono(11)).textSelection(.enabled)
            KExplanation(String(localized: "Rename projects below. Give groups the same name to merge them, or change each note's assignment. Original notes stay intact; Knode adds editable context indexes and part-of links. It does not infer decisions or invent a project status."))
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 9) {
                    ForEach(plan.groups.indices.map { ReviewRow(section: "group", index: $0) }) { row in
                        let i = row.index
                        KTextField(String(localized: "Project name"), text: $plan.groups[i].name)
                    }
                    KButton(String(localized: "Add project"), icon: .add, size: .small) { plan.groups.append(ImportGroup(id: UUID().uuidString, name: String(localized: "New project"))) }
                    Divider()
                    if !destinations.isEmpty {
                        ProjectDestinationsView(destinations: destinations, spaceName: name)
                        Divider()
                    }
                    if !trackedRepositories.isEmpty {
                        repositoryDocuments
                        Divider()
                    }
                    Text("\(included) of \(plan.documents.count) Markdown documents selected").font(KFont.ui(12))
                    bulkAssignment
                    Text("\(matchingDocuments.count) documents match this path filter").font(KFont.ui(11))
                    ForEach(matchingDocuments.map { ReviewRow(section: "document", index: $0) }) { row in
                        let i = row.index
                        HStack {
                            Toggle(isOn: $plan.documents[i].include) { Text(plan.documents[i].path).font(KFont.mono(11)).lineLimit(2) }
                            Spacer()
                            Picker("Project", selection: $plan.documents[i].project) {
                                ForEach(plan.groups) { group in Text(group.name).tag(group.id) }
                            }
                            .labelsHidden().frame(width: 190)
                        }
                    }
                    Divider()
                    Text("Review before continuing").font(KFont.ui(13))
                    ForEach(plan.warningTexts.indices.map { ReviewRow(section: "warning", index: $0) }) { row in
                        Text("• " + plan.warningTexts[row.index]).font(KFont.ui(11)).textSelection(.enabled)
                    }
                }
            }.frame(height: 300)
            if mode != "empty" {
                Toggle("Also bring the conversations your agents (Claude Code, Codex…) held in these project folders, each in its project.", isOn: $bringsSessions)
                    .font(KFont.ui(12))
                    .onChange(of: bringsSessions) { _, on in
                        sessionsPreview = nil
                        if on { Task { await previewSessions() } }
                    }
                if bringsSessions, let sessionsPreview { sessionsSummary(sessionsPreview) }
            }
            Toggle("I reviewed the assignments and compatibility notes. Create a separate copy with capture off.", isOn: $acknowledged)
                .font(KFont.ui(12))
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
            Text("Documentation tracked in your repositories").font(KFont.ui(13))
            KExplanation(String(localized: "These start unchecked: they live with their code, where agents read them, and a copy here would not follow their changes. Turn a repository on if it keeps your own notes, such as a status note or session logs."))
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
            }
        }
    }

    private var bulkAssignment: some View {
        HStack {
            KTextField(String(localized: "Filter paths, e.g. Projects/Knode/"), text: $documentFilter)
            Picker("Assign to", selection: $bulkProject) {
                Text("Choose project").tag("")
                ForEach(plan.groups) { group in Text(group.name).tag(group.id) }
            }.frame(width: 180)
            KButton(String(localized: "Assign matches"), size: .small) {
                for index in matchingDocuments { plan.documents[index].project = bulkProject }
                acknowledged = false
            }.disabled(documentFilter.isEmpty || bulkProject.isEmpty || matchingDocuments.isEmpty)
        }
    }

    private var completion: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let result {
                KExplanation(String(localized: "Created \(result.contexts.count) projects from your folders, each with its notes, the projects inside it and related projects. The import left your original source unchanged; edits here are independent. Optional instruction installation is a separate file edit."))
                Text(result.contexts.keys.sorted().joined(separator: ", ")).font(KFont.ui(13))
                if let brought = result.conversations {
                    Text("Brought \(brought.brought) agent conversations into their projects.").font(KFont.ui(12))
                    if brought.redacted > 0 {
                        Text("\(brought.redacted) likely secrets in them were replaced with [redacted].").font(KFont.ui(12))
                    }
                }
                if let message = result.conversationsError {
                    KErrorText(message).textSelection(.enabled)
                    KButton(String(localized: "Try bringing conversations again"), icon: .chat, size: .small) { Task { await retrySessions() } }
                }
                if let leftOut = result.leftOut, !leftOut.isEmpty {
                    let count = leftOut.values.reduce(0) { $0 + $1.count }
                    KExplanation(String(localized: "\(count) links point to documents you left out. That is expected: they stay as written."))
                }
                if !result.unresolved.isEmpty || !result.report.attachments.isEmpty || !result.report.unlinked.isEmpty {
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 5) {
                            Text("Items to review").font(KFont.ui(13))
                            ForEach(result.unresolved.keys.sorted(), id: \.self) { path in
                                Text("\(path): unresolved \(result.unresolved[path, default: []].joined(separator: ", "))").font(KFont.mono(11))
                            }
                            ForEach(Array(result.report.unlinked.enumerated()), id: \.offset) { _, item in
                                Text("\(item.path): \(item.reason)").font(KFont.mono(11))
                            }
                            ForEach(Array(result.report.attachments.prefix(30)), id: \.self) { path in Text("Not imported as an attachment: \(path)").font(KFont.mono(11)) }
                            if result.report.attachments.count > 30 {
                                Text("\(result.report.attachments.count) unused/source files in total. The full report is saved as onboarding.json in this copy.").font(KFont.ui(11))
                            }
                        }
                    }.frame(maxHeight: 110)
                }
                Divider()
                KExplanation(String(localized: "Optional: connect Codex to this copy with read/write access. This replaces its Knode MCP connection and saves a private recovery snapshot. Other MCP servers and existing space grants remain unchanged. No content is sent to a model by this tutorial. Content Codex retrieves later goes to its model provider."))
                KButton(connected ? String(localized: "Codex connected") : String(localized: "Connect Codex"), icon: .link) { Task { await connectCodex() } }.disabled(connected)
                AgentCheckView(checks: checks, agent: "codex", title: ConnectableAgent.codex.title)
                KExplanation(String(localized: "Optional: add Knode's memory instructions to a working folder. You see the exact text first. Only that file is edited, with a numbered backup, and it does not connect the agent or give it access. In a notes import, a folder you brought in cannot be chosen, so your source stays unchanged."))
                HStack {
                    KSegmented(selection: $instructionsAgent, options: InstructionsPreview.agents.map { KOption($0, $0.title) })
                        .disabled(busy)
                    KButton(String(localized: "Choose working folder"), icon: .folder, size: .small) { Task { await previewInstructions() } }
                    if let instructions, workingFolder != nil {
                        KButton(instructions.applied ? String(localized: "Instructions installed") : String(localized: "Install this text"), size: .small) { Task { await installInstructions() } }
                            .disabled(instructions.applied || instructions.upToDate)
                    }
                }
                .onChange(of: instructionsAgent) { _, _ in
                    guard let workingFolder else { return }
                    Task { await loadInstructions(for: workingFolder) }
                }
                if let instructions { InstructionsPreviewView(preview: instructions) }
                KExplanation(String(localized: "After connecting, start a fresh Codex session. Ask: ‘Find my project context in Knode. Tell me what is documented, what is unverified and what we should do next.’ Save a small checkpoint, then retrieve it from another session. Claude can be connected later."))
                HStack {
                    KButton(String(localized: "Archive copy and start again"), kind: .destructive, size: .small) { confirmArchive = true }
                    Spacer()

                }
                if confirmArchive {
                    KExplanation(String(localized: "Archive keeps all notes and edits in a recoverable .knode copy. It removes agent access to this space and briefly reconnects the memory service. The previous Codex configuration is restored if it has not changed since setup; otherwise it is left untouched for review. Instruction-file edits are separate; their backups remain in the working folder. Your original source is never deleted."))
                    HStack {
                        KButton(String(localized: "Keep this copy")) { confirmArchive = false }
                        KButton(String(localized: "Confirm archive"), kind: .destructive) { Task { await archiveCopy() } }
                    }
                }
            }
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
