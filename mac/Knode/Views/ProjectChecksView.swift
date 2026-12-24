import SwiftUI

/// Each project of a space in one place: where its conversations go, what each connected agent may
/// do there and where it saves, and the step that solves what is wrong. In Settings > Spaces, and
/// after creating a space.
struct ProjectChecksSection: View {
    let space: URL
    /// The folders shown above: when they change, the projects are checked again.
    let folders: [SpaceFolder]
    @Environment(\.runKnode) private var run
    @State private var checks: ProjectChecksModel?

    private var hasProjects: Bool { folders.contains { $0.knownKind == .project } }

    var body: some View {
        Group {
            if hasProjects {
                KSettingsSection(String(localized: "Projects and agents")) {
                    KButton(String(localized: "Check again"), icon: .search, size: .small) { Task { await checks?.load() } }
                        .disabled(checks == nil || checks?.isBusy == true)
                } content: {
                    KExplanation(String(localized: "A project folder decides where its conversations go. It does not change the space an agent's settings fix it to, or what an agent may do: here is what each one does today."))
                    if let checks { content(checks) }
                }
            }
        }
        .task(id: folders) {
            guard hasProjects else { return }
            let checks = checks ?? ProjectChecksModel(refusal: ConnectAgentsModel.refusalHere, run: run)
            self.checks = checks
            await checks.load()
        }
    }

    @ViewBuilder private func content(_ checks: ProjectChecksModel) -> some View {
        switch checks.state {
        case .loading:
            HStack(spacing: KSpace.x2) { KSpinner(); KExplanation(String(localized: "Checking your projects")) }
        case .failed(let message):
            KErrorText(message)
        case .loaded(let report):
            if !report.anyAgent {
                KExplanation(String(localized: "No agent is connected yet. Connect one in Settings > Agents."))
            }
            if !report.accessKnown {
                KWarningText(String(localized: "Knode Service did not answer, so what the agents may do is not known."))
            }
            ForEach(report.projects(in: space)) { project in
                KHairline()
                ProjectCheckRow(project: project, checks: checks)
            }
        }
        if let error = checks.errorMessage {
            KErrorText(error)
        }
    }
}

/// One project, its agents and its instructions.
private struct ProjectCheckRow: View {
    let project: ProjectCheck
    let checks: ProjectChecksModel
    @Environment(\.kTheme) private var theme
    @Environment(\.kOverlays) private var overlays

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x3) {
            VStack(alignment: .leading, spacing: 3) {
                HStack(alignment: .firstTextBaseline, spacing: KSpace.x2) {
                    Text(project.title).font(KFont.ui(13, .semibold))
                    Text(project.path).font(KFont.mono(11)).foregroundStyle(theme.muted).lineLimit(1).truncationMode(.middle)
                }
                KExplanation(project.destinationText)
            }
            ForEach(project.agents) { agent in row(agent) }
            ForEach(project.instructions) { one in row(one) }
            if let preview = checks.preview, preview.project == project.id {
                InstructionsPreviewView(preview: preview.text)
                HStack(spacing: KSpace.x2) {
                    Spacer()
                    KButton(String(localized: "Cancel"), size: .small) { checks.closePreview() }
                    KButton(String(localized: "Install this text"), icon: .done, kind: .primary, size: .small) { Task { await checks.installInstructions() } }
                }
            }
        }
        .disabled(checks.isBusy)
        .accessibilityElement(children: .contain)
    }

    private func row(_ agent: ProjectCheck.Agent) -> some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            HStack(alignment: .firstTextBaseline, spacing: KSpace.x2) {
                Text(agent.title).font(KFont.ui(12, .medium))
                Spacer(minLength: KSpace.x2)
                Text(Self.access(agent)).font(KFont.ui(12)).foregroundStyle(theme.muted).multilineTextAlignment(.trailing)
            }
            if let check = agent.check {
                ForEach(Array(check.problems.enumerated()), id: \.offset) { _, problem in
                    KWarningText(problem.text)
                    if let fix = problem.fix {
                        KButton(fix.title(for: agent.title), icon: fix.kind == .grant ? .key : .connect, size: .small) { confirm(fix, for: agent) }
                            .padding(.leading, 14 + KSpace.x2)
                    }
                }
                ForEach(check.noteTexts, id: \.self) { KExplanation($0) }
            }
        }
    }

    /// What the agent may do in the space of the project, or in each when it has several.
    static func access(_ agent: ProjectCheck.Agent) -> String {
        guard agent.may.count > 1 else { return agent.may.first?.level.title ?? "" }
        return agent.may.map { "\($0.spaceName): \($0.level.title)" }.joined(separator: ", ")
    }

    private func row(_ one: ProjectCheck.Instructions) -> some View {
        HStack(spacing: KSpace.x2) {
            KExplanation(one.text)
            Spacer(minLength: KSpace.x2)
            if let agent = ConnectableAgent(rawValue: one.agent) {
                switch one.state {
                case .missing, .outdated:
                    KButton(one.state == .missing ? String(localized: "See and add") : String(localized: "See and update"), size: .small) {
                        Task { await checks.showInstructions(agent, in: project) }
                    }
                case .current:
                    KButton(String(localized: "Remove"), kind: .ghost, size: .small) { confirmRemoval(of: one, for: agent) }
                case .broken, .unreadable, .overridden:
                    EmptyView()
                }
            }
        }
    }

    private func confirm(_ fix: AgentFix, for agent: ProjectCheck.Agent) {
        overlays?.confirmation = fix.confirmation(for: agent.title) { [checks] in await checks.apply(fix) }
    }

    private func confirmRemoval(of one: ProjectCheck.Instructions, for agent: ConnectableAgent) {
        overlays?.confirmation = KConfirmation(
            title: String(localized: "Remove Knode's instructions from \(one.fileName)?"),
            message: String(localized: "Only the text Knode wrote is removed. The file as it was is kept next to it, with a number."),
            confirmTitle: String(localized: "Remove"),
            isDestructive: true
        ) { [checks, project] in Task { await checks.removeInstructions(agent, in: project) } }
    }
}

extension AgentFix {
    /// Asks the person before `take` does it, saying what it changes.
    @MainActor func confirmation(for agent: String, take: @escaping @MainActor () async -> Void) -> KConfirmation {
        KConfirmation(title: title(for: agent) + "?", message: explanation(for: agent), confirmTitle: confirmTitle) { Task { await take() } }
    }
}

extension ConnectAgentsModel {
    /// Why agents' settings must not be written by this copy of Knode, if so.
    static var refusalHere: String? {
        moveFirst(
            executable: CommandLineTool.forThisApp.executable().resolvingSymlinksInPath(),
            bundle: Bundle.main.bundleURL.resolvingSymlinksInPath(),
            home: FileManager.default.homeDirectoryForCurrentUser
        )
    }
}
