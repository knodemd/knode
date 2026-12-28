import KnodeBrand
import SwiftUI

/// Settings > Agents and access: every agent of this machine, its key, and what it may do in each
/// space. Agents are connected with `knode connect`, from here or from the terminal.
struct AgentsSettingsView: View {
    @Environment(AgentsModel.self) private var agents
    @Environment(AppModel.self) private var model
    @Environment(\.kOverlays) private var overlays
    @State private var checks: AgentChecks

    init() {
        _checks = State(initialValue: AgentChecks(refusal: ConnectAgentsModel.refusalHere) { arguments in
            try await KnodeCommand.withShellPath().run(arguments)
        })
    }

    var body: some View {
        KSettingsPane {
            KSettingsSection(String(localized: "What each one may do")) {
                KButton(String(localized: "Connect an agent"), icon: .connect, kind: .primary, size: .small) { overlays?.connecting = .claudeCode }
                    .disabled(agents.isBusy)
            } content: {
                GrantsExplanation()
            }
            if agents.state == .serviceStopped {
                ServiceStoppedNotice()
            } else if agents.state == .loaded, agents.agents.isEmpty {
                KCard(padding: 0) {
                    KEmptyState(icon: .people, title: String(localized: "No agents yet"), message: String(localized: "Connect one to let it read or write your spaces."))
                        .frame(height: 220)
                }
            } else if agents.state == .loading, agents.agents.isEmpty {
                HStack(spacing: KSpace.x2) { KSpinner(); KExplanation(String(localized: "Loading agents")) }
            }
            ForEach(agents.agents) { agent in
                KCard(padding: KSpace.x4) {
                    VStack(alignment: .leading, spacing: KSpace.x3) {
                    AgentDetails(agent: agent, claim: agents.claims[agent.name], onConnect: { overlays?.connecting = $0 }) { confirmRevoke(agent) }
                    if let connectable = ConnectableAgent.checkable(agent) {
                        KHairline()
                        AgentCheckSection(agent: connectable, checks: checks)
                    }
                    KHairline()
                    let spaces = AgentSpaces.rows(for: agent, sidebar: model.sidebarSpaces)
                    if spaces.isEmpty {
                        KExplanation(String(localized: "No spaces yet."))
                    }
                    ForEach(spaces) { space in
                        GrantPicker(agent: agent, title: space.title, icon: space.icon, url: space.url)
                    }
                    }
                }
            }
            if let error = agents.errorMessage {
                KErrorText(error)
            }
        }
        .task { await agents.load() }
        .task(id: agents.agents.compactMap(ConnectableAgent.checkable).map(\.rawValue)) {
            for agent in agents.agents.compactMap(ConnectableAgent.checkable) where checks.results[agent.rawValue] == nil {
                await checks.check(agent.rawValue)
            }
        }
    }

    private func confirmRevoke(_ agent: AgentInfo) {
        overlays?.confirmation = KConfirmation(
            title: String(localized: "Revoke \(agent.name)?"),
            message: String(localized: "It loses access to every space at once. What it wrote stays. You can connect it again."),
            confirmTitle: String(localized: "Revoke"),
            isDestructive: true
        ) { [agents] in Task { await agents.revoke(agent) } }
    }
}

/// Which agents may do what in one space: from the Space menu and the space's context menu.
struct SpaceAccessSheet: View {
    @Environment(AgentsModel.self) private var agents
    @Environment(AppModel.self) private var model
    @Environment(\.openSettings) private var openSettings
    @Environment(\.kOverlays) private var overlays
    let url: URL

    var body: some View {
        KSheetSurface(width: 560) {
            KSheetTitle(kicker: String(localized: "Agent access"), title: spaceName, close: close)
            GrantsExplanation()
            if agents.state == .serviceStopped {
                ServiceStoppedNotice()
            } else {
                KCard(padding: KSpace.x4) {
                    VStack(alignment: .leading, spacing: KSpace.x3) {
                        if agents.state == .loaded, agents.agents.isEmpty {
                            KExplanation(String(localized: "No agents yet."))
                        }
                        ForEach(agents.agents) { agent in
                            GrantPicker(agent: agent, title: agent.name, icon: nil, url: url)
                        }
                    }
                }
            }
            if let error = agents.errorMessage {
                KErrorText(error)
            }
            HStack(spacing: KSpace.x2) {
                KButton(String(localized: "All agents"), icon: .settings, kind: .ghost) {
                    SettingsTab.select(.agents)
                    openSettings()
                }
                Spacer()
                KButton(String(localized: "Connect an agent"), icon: .connect) { overlays?.connecting = .claudeCode }
                    .disabled(agents.isBusy)
                Button(action: close) { HStack(spacing: 8) { KIcon(.done, size: .sm); Text("Done") } }
                    .buttonStyle(KButtonStyle(kind: .primary))
                    .keyboardShortcut(.defaultAction)
            }
        }
        .frame(minHeight: 480, alignment: .top)
        .knodeTheme()
        .task { await agents.load() }
    }

    private func close() {
        if model.sheet != nil { model.sheet = nil }
    }

    private var spaceName: String {
        let item = model.sidebarSpaces.first { $0.url == url.standardizedFileURL }
        let name = item?.name ?? url.deletingPathExtension().lastPathComponent
        return item?.icon.map { "\($0) \(name)" } ?? name
    }
}

/// Runs `knode connect <agent>` and shows what it printed.
struct ConnectAgentView: View {
    @Environment(AgentsModel.self) private var agents
    @Environment(\.kTheme) private var theme
    @State private var agent: ConnectableAgent
    let close: () -> Void

    init(initial: ConnectableAgent, close: @escaping () -> Void) {
        _agent = State(initialValue: initial)
        self.close = close
    }

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetTitle(kicker: String(localized: "Connect an agent"), title: String(localized: "Which one?"), close: close)
            KWrap(spacing: KSpace.x2) {
                ForEach(ConnectableAgent.allCases, id: \.self) { one in AgentPick(agent: one, isSelected: one == agent) { agent = one } }
            }
            KFlow([.init(.agent(agent.rawValue), agent.title), .init(.key, String(localized: "A key of its own")), .init(.knode, String(localized: "The space for agents"), isFilled: true)])
            KExplanation(String(localized: "At first, it can read and write only in the space for agents. What it reads goes to its provider."))
            KMore(String(localized: "What connecting does")) {
                KExplanation(String(localized: "Knode keeps the key in your Keychain and adds itself to the settings of \(agent.title), as knode connect \(agent.rawValue) does."))
                KExplanation(String(localized: "If it was connected before, it gets a new key and the old one stops working."))
            }

            if let output = agents.connectOutput, output.agent == agent {
                VStack(alignment: .leading, spacing: KSpace.x2) {
                    HStack(spacing: KSpace.x2) {
                        KIcon(output.succeeded ? (output.preview ? .show : .done) : .warning, size: .sm,
                              color: output.succeeded ? (theme.mark) : theme.danger)
                        Text(output.preview ? String(localized: "What it will do") : (output.succeeded ? String(localized: "Connected") : String(localized: "It did not work")))
                            .kLineStyle(11)
                            .foregroundStyle(output.succeeded ? theme.fg : theme.danger)
                    }
                    KScrollView {
                        Text(output.text.isEmpty ? String(localized: "No output.") : output.text)
                            .font(KFont.mono(12))
                            .foregroundStyle(theme.fg)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(KSpace.x3)
                    }
                    .frame(height: 160)
                    .background(RoundedRectangle(cornerRadius: KRadius.row, style: .continuous).fill(theme.bg))
                    .overlay(RoundedRectangle(cornerRadius: KRadius.row, style: .continuous).strokeBorder(theme.line))
                }
            }

            HStack(spacing: KSpace.x2) {
                KButton(String(localized: "Show what it will do"), icon: .show, kind: .ghost) {
                    Task { await agents.connect(agent, preview: true) }
                }
                .disabled(agents.isBusy)
                Spacer()
                if agents.isBusy { KSpinner() }
                KButton(String(localized: "Close"), action: close)
                Button { Task { await agents.connect(agent, preview: false) } } label: {
                    HStack(spacing: 8) { KIcon(.connect, size: .sm); Text("Connect") }
                }
                .buttonStyle(KButtonStyle(kind: .primary))
                .keyboardShortcut(.defaultAction)
                .disabled(agents.isBusy)
            }
        }
        .onAppear { agents.clearConnectOutput() }
    }
}

/// What grants do, and what they do not: the three levels side by side.
struct GrantsExplanation: View {
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x4) {
            HStack(alignment: .top, spacing: KSpace.x4) {
                ForEach(GrantLevel.allCases, id: \.self) { level in
                    HStack(alignment: .top, spacing: KSpace.x3) {
                        KTile(level.glyph, size: 30, isFilled: level == .write)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(level.title).font(KFont.ui(13, .semibold)).foregroundStyle(theme.fg)
                            KExplanation(level.meaning)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .topLeading)
                    .accessibilityElement(children: .combine)
                }
            }
            KMore(String(localized: "What this does not stop")) {
                KExplanation(String(localized: "These permissions cover what an agent asks Knode. A program that can open all your files could open a space too, or run the knode command as you."))
            }
        }
    }
}

extension GrantLevel {
    /// What a level lets an agent do, in a few words.
    var meaning: String {
        switch self {
        case .none: String(localized: "It never knows the space exists.")
        case .read: String(localized: "It searches and reads.")
        case .write: String(localized: "It also saves, and undoes its own changes.")
        }
    }
}

/// Agents are managed through Knode Service: offers to start it.
struct ServiceStoppedNotice: View {
    @Environment(AgentsModel.self) private var agents

    var body: some View {
        KBanner(.warning, title: String(localized: "Knode Service is not running"),
                message: String(localized: "Agents and their access are managed through Knode Service. Start it to see and change them."), actions: {
            KButton(String(localized: "Start"), icon: .play, kind: .primary, size: .small) {
                Task { await agents.startServiceAndLoad() }
            }
            .disabled(agents.isBusy)
        })
    }
}

/// One agent to connect, as its logo and name.
private struct AgentPick: View {
    let agent: ConnectableAgent
    let isSelected: Bool
    let action: () -> Void
    @Environment(\.kTheme) private var theme
    @State private var hovering = false

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: KRadius.row, style: .continuous)
        Button(action: action) {
            HStack(spacing: KSpace.x2) {
                KTile(.agent(agent.rawValue), size: 26, isFilled: isSelected)
                Text(agent.title).font(KFont.ui(13, .medium)).foregroundStyle(theme.fg).lineLimit(1)
            }
            .padding(.leading, 6)
            .padding(.trailing, KSpace.x3)
            .frame(height: 38)
            .background(shape.fill(isSelected ? theme.highlight : hovering ? theme.hoverFill : .clear))
            .overlay(shape.strokeBorder(isSelected ? theme.indigo : theme.line, lineWidth: isSelected ? 1.5 : 1))
            .contentShape(shape)
        }
        .buttonStyle(KPlainButtonStyle())
        .onHover { hovering = $0 }
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}

/// The top of an agent's card: its logo, its name, whether its key works, and what can be done.
struct AgentDetails: View {
    let agent: AgentInfo
    /// Who a remote agent says it is, when it is connected.
    var claim: String?
    let onConnect: (ConnectableAgent) -> Void
    let onRevoke: () -> Void
    @Environment(AgentsModel.self) private var agents
    @Environment(\.kTheme) private var theme

    var body: some View {
        HStack(spacing: KSpace.x3) {
            KTile(agent.isRemote && KLogo(agent.kind) == nil ? .glyph(.web) : .agent(agent.kind), size: 40)
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: KSpace.x2) {
                    Text(ConnectableAgent(agent: agent.kind).map { agent.name == agent.kind ? $0.title : agent.name } ?? agent.name)
                        .font(KFont.ui(15, .semibold)).foregroundStyle(theme.fg).lineLimit(1)
                    if agent.isRemote { KChip(String(localized: "Remote"), icon: .web, kind: .accent) }
                }
                Text(detail).font(KFont.ui(12)).foregroundStyle(theme.muted).lineLimit(2)
                    .kTooltip(agent.validKey.map { String(localized: "Fingerprint \($0.fingerprint). The key itself stays in your Keychain.") })
            }
            Spacer(minLength: KSpace.x3)
            if agent.validKey != nil {
                KButton(String(localized: "Revoke"), icon: .key, kind: .destructive, size: .small, action: onRevoke).disabled(agents.isBusy)
            } else {
                KChip(String(localized: "Revoked"))
                if let connectable = ConnectableAgent(agent: agent.kind) {
                    KButton(String(localized: "Connect again"), icon: .connect, size: .small) { onConnect(connectable) }
                }
            }
        }
    }

    private var detail: String {
        if agent.isRemote { return claim ?? String(localized: "It is not connected now.") }
        return String(localized: "Added \(agent.created.formatted(.dateTime.day().month(.abbreviated).year()))")
    }
}

/// The level of one agent in one space.
struct GrantPicker: View {
    @Environment(AgentsModel.self) private var agents
    @Environment(\.kTheme) private var theme
    let agent: AgentInfo
    let title: String
    let icon: String?
    let url: URL

    var body: some View {
        let grant = agent.grant(for: url)
        if grant != nil, !FileManager.default.fileExists(atPath: url.path) {
            KSettingRow(title, detail: String(localized: "Missing: this space is not there any more"), icon: icon) {
                KButton(String(localized: "Forget"), kind: .ghost, size: .small) { Task { await agents.forget(url, for: agent) } }
                    .disabled(agents.isBusy)
            }
        } else if grant != nil, grant?.level == nil {
            KSettingRow(title, detail: String(localized: "Space unavailable"), icon: icon) { EmptyView() }
        } else {
            KSettingRow(title, detail: agent.validKey == nil ? String(localized: "Revoked: connect it again first.") : nil, icon: icon) {
                Text(agent.level(for: url).title).font(KFont.ui(12)).foregroundStyle(theme.muted)
                KSegmented(selection: Binding(
                    get: { agent.level(for: url) },
                    set: { level in Task { await agents.setLevel(level, for: agent, in: url) } }
                ), options: GrantLevel.allCases.map { KOption($0, $0.title, icon: $0.glyph) }, showsTitles: false)
                .fixedSize()
                .disabled(agents.isBusy || agent.validKey == nil)
            }
        }
    }
}

extension GrantLevel {
    var glyph: KGlyph {
        switch self {
        case .none: .hide
        case .read: .show
        case .write: .edit
        }
    }
}

/// The spaces an agent's access is shown for: the spaces in the sidebar, then any other space it
/// was given a level in.
enum AgentSpaces {
    struct Row: Identifiable, Hashable {
        var url: URL
        var title: String
        var icon: String?
        var id: URL { url }
    }

    static func rows(for agent: AgentInfo, sidebar: [SpaceItem]) -> [Row] {
        var rows = sidebar.filter { !$0.isExample && !$0.isMissing }.map { Row(url: $0.url, title: $0.name, icon: $0.icon) }
        let known = Set(rows.map { AgentInfo.canonicalPath($0.url) })
        for grant in agent.spaces {
            let url = URL(filePath: grant.space, directoryHint: .isDirectory)
            guard !known.contains(AgentInfo.canonicalPath(url)) else { continue }
            rows.append(Row(url: url, title: url.deletingPathExtension().lastPathComponent, icon: nil))
        }
        return rows
    }
}

/// Connect your AIs: the agents of this machine, Claude Code first, each with a Connect button,
/// and what to do next once one is connected. On the first run and in Get started.
struct ConnectAgentsPanel: View {
    @Environment(AppModel.self) private var model
    @Environment(\.kTheme) private var theme
    @State private var connect: ConnectAgentsModel
    @State private var checks: AgentChecks
    @State private var space: URL?

    /// - Parameter run: runs `knode` with these arguments and returns what it printed.
    init(run: @escaping @MainActor ([String]) async throws -> String = KnodeCommand.runWithShellPath) {
        _connect = State(initialValue: ConnectAgentsModel(refusal: ConnectAgentsModel.refusalHere, run: run))
        _checks = State(initialValue: AgentChecks(refusal: ConnectAgentsModel.refusalHere, run: run))
    }

    /// What the checks depend on: the chosen space and the agents connected.
    private var checkKey: [String] {
        [space?.path(percentEncoded: false) ?? ""] + connect.agents.filter(\.connected).map(\.agent)
    }

    private var spaces: [SpaceItem] { model.usableSpaces }

    /// Why no agent can be connected now, if so.
    private var waitsForSpace: String? {
        guard spaces.isEmpty else { return nil }
        return model.awaySpaces.isEmpty
            ? String(localized: "Create your space first.")
            : String(localized: "You can connect agents once the space is back.")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x3) {
            if let refusal = connect.refusal {
                KBanner(.warning, title: String(localized: "Knode is not in Applications"), message: refusal, actions: {
                    KButton(String(localized: "Move to Applications"), icon: .folder, kind: .primary, size: .small) {
                        Task { _ = await ApplicationMover().offerToMove(evenIfDeclined: true) }
                    }
                })
            }
            if spaces.isEmpty {
                if let away = model.awaySpaces.first(where: \.isDefault) ?? model.awaySpaces.first {
                    KBanner(.warning, title: String(localized: "\u{201C}\(away.name)\u{201D} is not on this Mac now"),
                            message: String(localized: "Connect the disk it is on, then come back to Knode. If it is gone for good, remove it from the list of spaces and create another."), actions: { EmptyView() })
                } else {
                    FirstSpaceField { space = $0 }
                }
            } else {
                KSettingRow(String(localized: "They will use")) {
                    KDropdown(selection: $space, options: spaces.map { KOption(Optional($0.url), $0.isDefault ? String(localized: "\($0.name) (space for agents)") : $0.name) }, size: .small)
                        .frame(width: 260)
                }
            }
            switch connect.state {
            case .loading:
                HStack(spacing: KSpace.x2) { KSpinner(); KExplanation(String(localized: "Looking for your agents")) }
            case .failed(let message):
                KErrorText(message).textSelection(.enabled)
                KButton(String(localized: "Check again"), icon: .search, size: .small) { Task { await connect.load() } }
            case .loaded where connect.agents.isEmpty:
                KExplanation(String(localized: "No agents found on this Mac. Install Claude Code or Codex, then check again."))
                KButton(String(localized: "Check again"), icon: .search, size: .small) { Task { await connect.load() } }
            case .loaded:
                KCard(padding: KSpace.x3) {
                    VStack(alignment: .leading, spacing: KSpace.x3) {
                        ForEach(connect.agents) { agent in
                            if agent != connect.agents.first { KHairline() }
                            row(agent)
                        }
                    }
                }
                if waitsForSpace != nil || connect.detectedNotConnected.count > 1 {
                    HStack {
                        if let waitsForSpace { KExplanation(waitsForSpace) }
                        Spacer()
                        KButton(String(localized: "Connect all"), icon: .connect, kind: .primary, size: .small) {
                            Task { await connect.connectAllDetected(space: space, defaultSpace: model.defaultSpaceURL) }
                        }
                        .disabled(connect.isBusy || waitsForSpace != nil || connect.refusal != nil || connect.detectedNotConnected.isEmpty)
                    }
                }
                KExplanation(String(localized: "At first, each one can read and write only in this space. What it reads goes to its provider."))
                KMore(String(localized: "What connecting does")) {
                    KExplanation(String(localized: "It gives the AI a key of its own, kept in your Keychain, and adds Knode to its settings."))
                    KExplanation(String(localized: "You can change what it may do in Settings > Agents and access."))
                }
            }
        }
        .task { await connect.load() }
        .task(id: checkKey) {
            // Without a space there is nothing to reach: creating one is what helps.
            guard !spaces.isEmpty else { return }
            for agent in connect.agents where agent.connected {
                await checks.check(agent.agent, space: space, defaultSpace: model.defaultSpaceURL)
            }
        }
        .onChange(of: spaces.map(\.url), initial: true) { _, urls in
            // The space for agents may be away: one that is here, then.
            if space == nil || !urls.contains(where: { $0.isSameSpace(as: space) }) {
                space = spaces.first(where: \.isDefault)?.url ?? urls.first
            }
        }
    }

    private func row(_ agent: AgentOnThisMachine) -> some View {
        VStack(alignment: .leading, spacing: KSpace.x1) {
            HStack(spacing: KSpace.x3) {
                KTile(.agent(agent.agent), size: 30)
                Text(agent.title).font(KFont.ui(13, .semibold))
                if !agent.detected { Text("Not found on this Mac").font(KFont.ui(11)).foregroundStyle(theme.muted) }
                Spacer()
                if agent.connected, case .checked(let check) = checks.results[agent.agent], !check.ok {
                    KChip(String(localized: "Needs attention"), icon: .warning, kind: .solid)
                } else if agent.connected {
                    KChip(String(localized: "Connected"), icon: .done, kind: .accent)
                } else if connect.outcomes[agent.agent] == .connecting {
                    KSpinner()
                } else {
                    KButton(String(localized: "Connect"), icon: .connect, size: .small) {
                        Task { await connect.connect(agent, space: space, defaultSpace: model.defaultSpaceURL) }
                    }
                    .disabled(connect.isBusy || waitsForSpace != nil || connect.refusal != nil)
                }
            }
            if connect.connectedNow.contains(agent.agent) {
                KExplanation(ConnectAgentsModel.nextStep(for: agent.title))
            }
            if agent.connected, !spaces.isEmpty {
                AgentCheckView(checks: checks, agent: agent.agent, title: agent.title)
            }
            switch connect.outcomes[agent.agent] {
            case .notConnected(let text), .failed(let text):
                KErrorText(text.isEmpty ? String(localized: "\(agent.title) is not connected yet.") : text).textSelection(.enabled)
            default:
                EmptyView()
            }
        }
    }
}

/// The Connect your AIs step on its own, after the `knode` command is installed on the first
/// run and from the Knode menu.
struct ConnectAgentsSheet: View {
    var run: @MainActor ([String]) async throws -> String = KnodeCommand.runWithShellPath
    @Environment(AppModel.self) private var model

    var body: some View {
        KSheetSurface(width: 560) {
            KSheetTitle(kicker: String(localized: "Get started"), title: String(localized: "Connect your AIs"), close: { model.sheet = nil })
            KSheetScroll { ConnectAgentsPanel(run: run) }
            HStack {
                Spacer()
                KButton(String(localized: "Done"), icon: .done, kind: .primary) { model.sheet = nil }
                    .keyboardShortcut(.defaultAction)
            }
        }
        .knodeTheme()
    }
}

/// Which space an agent reaches, in Settings: checked against the default space, or against a
/// project folder the person picks. It never changes anything.
struct AgentCheckSection: View {
    let agent: ConnectableAgent
    let checks: AgentChecks

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            HStack(spacing: KSpace.x2) {
                Text("Space it reaches").kLineStyle(10)
                Spacer()
                KButton(String(localized: "Check a project"), icon: .folder, size: .small) {
                    guard let project = SpacePanels.chooseFolder(title: String(localized: "Check a Project"), message: String(localized: "Checks whether \(agent.title) reaches the space this folder's conversations go to. Nothing is changed.")) else { return }
                    Task { await checks.check(agent.rawValue, project: project) }
                }
                KButton(String(localized: "Check again"), icon: .search, size: .small) { Task { await checks.check(agent.rawValue) } }
            }
            .disabled(checks.results[agent.rawValue] == .checking)
            AgentCheckView(checks: checks, agent: agent.rawValue, title: agent.title)
        }
    }
}

/// What `knode connect <agent> --check` found: OK, or each problem with the button that solves
/// it, which asks first. A problem no single step solves shows its commands, to run in Terminal.
struct AgentCheckView: View {
    let checks: AgentChecks
    /// What to type after `knode connect`.
    let agent: String
    /// Its name for people.
    let title: String
    @Environment(AgentsModel.self) private var agents: AgentsModel?
    @Environment(\.kTheme) private var theme
    @Environment(\.kOverlays) private var overlays

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            result
            if let error = checks.errors[agent] { KErrorText(error).textSelection(.enabled) }
        }
        .disabled(checks.applying.contains(agent))
    }

    private func confirm(_ fix: AgentFix) {
        overlays?.confirmation = fix.confirmation(for: title) { [checks, agents, agent] in
            await checks.apply(fix, for: agent)
            await agents?.load()
        }
    }

    @ViewBuilder private var result: some View {
        switch checks.results[agent] {
        case nil:
            EmptyView()
        case .checking:
            HStack(spacing: KSpace.x2) { KSpinner(); KExplanation(String(localized: "Checking which space it reaches")) }
        case .failed(let message):
            KErrorText(message)
        case .checked(let check):
            VStack(alignment: .leading, spacing: KSpace.x2) {
                if check.ok {
                    HStack(alignment: .firstTextBaseline, spacing: KSpace.x2) {
                        KIcon(.done, size: .sm, color: theme.mark)
                        Text(Self.okText(check)).font(KFont.ui(12)).foregroundStyle(theme.fg)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                ForEach(Array(check.problems.enumerated()), id: \.offset) { _, problem in
                    KWarningText(problem.text)
                    if let fix = problem.fix {
                        KButton(fix.title(for: title), icon: fix.kind == .grant ? .key : .connect, size: .small) { confirm(fix) }
                            .padding(.leading, 14 + KSpace.x2)
                    } else {
                        ForEach(problem.commands, id: \.self) { command in
                            SuggestedCommand(command: command)
                        }
                    }
                }
                ForEach(check.noteTexts, id: \.self) { note in KExplanation(note) }
                if check.problems.contains(where: { $0.fix == nil && !$0.commands.isEmpty }) {
                    KExplanation(String(localized: "Nothing was changed. Run the command in Terminal, then check again."))
                }
            }
        }
    }

    /// What an OK check says, in one sentence.
    static func okText(_ check: AgentCheck) -> String {
        let space = check.intended.map { String(localized: "\u{201C}\($0.shown)\u{201D}") } ?? String(localized: "its space")
        let project = check.project.map { URL(filePath: $0).lastPathComponent }
        return switch (project, check.access) {
        case (let project?, "write"): String(localized: "Reaches \(space), where the conversations of \(project) go, and may read and write there.")
        case (let project?, "read"): String(localized: "Reaches \(space), where the conversations of \(project) go, and may read there.")
        case (let project?, _): String(localized: "Reaches \(space), where the conversations of \(project) go.")
        case (nil, "write"): String(localized: "Reaches \(space), and may read and write there.")
        case (nil, "read"): String(localized: "Reaches \(space), and may read there.")
        case (nil, _): String(localized: "Reaches \(space).")
        }
    }
}

/// A command the check suggests, to copy into Terminal.
struct SuggestedCommand: View {
    let command: String
    @Environment(\.kTheme) private var theme

    var body: some View {
        HStack(spacing: KSpace.x2) {
            Text(command).font(KFont.mono(12)).foregroundStyle(theme.fg).textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
            KIconButton(.copy, title: String(localized: "Copy command"), size: .small) {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(command, forType: .string)
            }
        }
        .padding(.horizontal, KSpace.x3)
        .padding(.vertical, KSpace.x1)
        .background(RoundedRectangle(cornerRadius: KRadius.row, style: .continuous).fill(theme.bg))
        .overlay(RoundedRectangle(cornerRadius: KRadius.row, style: .continuous).strokeBorder(theme.line))
        .padding(.leading, 14 + KSpace.x2)
    }
}
