import AppKit
import KnodeBrand
import SwiftUI

/// The sections of the settings window, in the order of its sidebar.
enum SettingsTab: String, CaseIterable, Hashable {
    case general, appearance, shortcuts
    case spaces, sources, recordings, search
    case agents, remote
    /// What was called Sync: the stored name of the section stays.
    case devices = "sync"
    case sharing
    case about

    /// The sections in the groups of the sidebar.
    enum Group: CaseIterable, Identifiable {
        case app, memory, agents, devices, about
        var id: Self { self }

        /// Nil for the groups that need no name: space sets them apart.
        var title: String? {
            switch self {
            case .app, .about: nil
            case .memory: String(localized: "Your memory")
            case .agents: String(localized: "Your AIs")
            case .devices: String(localized: "Devices and people")
            }
        }

        var tabs: [SettingsTab] {
            switch self {
            case .app: [.general, .appearance, .shortcuts]
            case .memory: [.spaces, .sources, .recordings, .search]
            case .agents: [.agents, .remote]
            case .devices: [.devices, .sharing]
            case .about: [.about]
            }
        }
    }

    /// The section the settings window shows, kept between openings; the main window and the
    /// menu bar panel set it to open the window on a section.
    static let storageKey = "KnodeSettingsTab"
    static let defaultTab = SettingsTab.general

    /// The section stored in `defaults`, or the first one when none or an unknown one is stored.
    static func selected(in defaults: UserDefaults = .standard) -> SettingsTab {
        defaults.string(forKey: storageKey).flatMap(SettingsTab.init(rawValue:)) ?? defaultTab
    }

    /// Makes the settings window show `tab`, now if it is open or the next time it opens.
    static func select(_ tab: SettingsTab, in defaults: UserDefaults = .standard) {
        defaults.set(tab.rawValue, forKey: storageKey)
    }

    /// Opens the settings window, on `tab` when one is given.
    @MainActor static func open(_ tab: SettingsTab?, with openSettings: OpenSettingsAction) {
        if let tab { select(tab) }
        NSApp.activate()
        openSettings()
    }

    var title: String {
        switch self {
        case .agents: String(localized: "Agents and access")
        case .remote: String(localized: "Remote access")
        case .sources: String(localized: "Sources")
        case .spaces: String(localized: "Spaces")
        case .devices: String(localized: "Devices")
        case .sharing: String(localized: "Sharing")
        case .recordings: String(localized: "Recordings")
        case .search: String(localized: "settings.search", defaultValue: "Search", comment: "Title of the settings of search, a noun")
        case .general: String(localized: "General")
        case .appearance: String(localized: "Appearance")
        case .shortcuts: String(localized: "Shortcuts")
        case .about: String(localized: "About Knode")
        }
    }

    /// One line under the title of the section.
    var subtitle: String {
        switch self {
        case .agents: String(localized: "Which agents reach your spaces, and what each one may do.")
        case .remote: String(localized: "Claude on your phone, claude.ai and ChatGPT, with your permission.")
        case .sources: String(localized: "Mail, chats, calendars and other apps that bring things into a space.")
        case .spaces: String(localized: "Where your spaces are, and what each one keeps.")
        case .devices: String(localized: "Your notes on your iPhone and your other computers.")
        case .sharing: String(localized: "The people in your spaces, and the links you made.")
        case .recordings: String(localized: "Transcripts, made on this Mac.")
        case .search: String(localized: "Search by meaning, on this Mac.")
        case .general: String(localized: "Knode Service, the space for agents, and the knode command.")
        case .appearance: String(localized: "Colors, and how your notes read.")
        case .shortcuts: String(localized: "The keys of every command. Click one to change it.")
        case .about: String(localized: "This version, help and the code.")
        }
    }

    var glyph: KGlyph {
        switch self {
        case .agents: .private
        case .remote: .web
        case .sources: .import
        case .spaces: .folder
        case .devices: .phone
        case .sharing: .people
        case .recordings: .chat
        case .search: .search
        case .general: .settings
        case .appearance: .show
        case .shortcuts: .keyCommand
        case .about: .info
        }
    }
}

/// The settings window: a sidebar of sections, as in System Settings, and the section beside it.
struct SettingsView: View {
    @AppStorage(SettingsTab.storageKey) private var tab = SettingsTab.defaultTab

    var body: some View {
        SettingsWindow(tab: $tab)
            .knodeTheme(background: true)
    }
}

private struct SettingsWindow: View {
    @Binding var tab: SettingsTab
    @State private var overlays = KOverlays()
    @Environment(RecordingsProcessor.self) private var recordings
    @Environment(SpeechModelStore.self) private var speechModels
    @Environment(\.kTheme) private var theme

    var body: some View {
        HStack(spacing: 0) {
            SettingsSidebar(tab: $tab)
                .frame(width: 224)
            KDivider(.vertical)
            VStack(alignment: .leading, spacing: 0) {
                HStack(alignment: .bottom, spacing: KSpace.x3) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(tab.title).kBlockStyle(17).foregroundStyle(theme.fg)
                        Text(tab.subtitle).font(KFont.ui(12)).foregroundStyle(theme.muted).lineLimit(1)
                    }
                    Spacer(minLength: 0)
                    if tab == .sources {
                        ConnectSourcesButton()
                    }
                }
                .padding(.horizontal, KSpace.x8)
                .frame(maxWidth: .infinity, minHeight: WindowChrome.barHeight + KSpace.x4, alignment: .bottomLeading)
                .padding(.bottom, KSpace.x3)
                .background {
                    theme.bg.gesture(WindowDragGesture())
                }
                KHairline()
                Group {
                    switch tab {
                    case .agents: AgentsSettingsView()
                    case .remote: RemoteAccessSettingsView()
                    case .sources: SourcesSettingsView()
                    case .spaces: SpacesSettingsView()
                    case .devices: DevicesSettingsView()
                    case .sharing: SharingSettingsView()
                    case .recordings: TranscriptionSettingsView(processor: recordings, models: speechModels)
                    case .search: SearchSettingsView()
                    case .general: GeneralSettingsView()
                    case .appearance: AppearanceSettingsView()
                    case .shortcuts: ShortcutsSettingsView()
                    case .about: AboutSettingsView()
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                .scrollEdgeEffectHidden(true, for: .all)
            }
            .frame(maxHeight: .infinity, alignment: .top)
            .background(theme.bg)
        }
        .kOverlayHost(overlays)
        .toolbarBackgroundVisibility(.hidden, for: .windowToolbar)
        .toolbar(removing: .title)
        .background(WindowChrome())
        .ignoresSafeArea(.container, edges: .top)
        .frame(minWidth: 820, idealWidth: 880, maxWidth: .infinity, minHeight: 560, idealHeight: 660, maxHeight: .infinity)
    }
}

/// The sections of the settings window, below the traffic lights so nothing sits under them, with a
/// search over every setting on top.
private struct SettingsSidebar: View {
    @Binding var tab: SettingsTab
    @Environment(\.kTheme) private var theme
    @FocusState private var focused: Bool
    @FocusState private var searching: Bool
    @State private var query = ""
    @State private var cursor: SettingsEntry.ID?

    var body: some View {
        let found = SettingsSearch.find(query)
        VStack(alignment: .leading, spacing: 0) {
            // The traffic lights sit in this band, as in the main window.
            Color.clear
                .frame(height: WindowChrome.barHeight)
                .contentShape(Rectangle())
                .gesture(WindowDragGesture())
            KSearchField(placeholder: String(localized: "Search settings"), text: $query, hint: KShortcut.find.keys, focus: $searching) {
                if let entry = found.first(where: { $0.id == cursor }) ?? found.first { show(entry) }
            }
            .onKeyPress(keys: [.upArrow, .downArrow]) { press in
                guard let move = KListMove(key: press.key), let next = KListNavigation.target(after: move, from: cursor ?? found.first?.id, in: found.map(\.id)) else { return .ignored }
                cursor = next
                return .handled
            }
            .onKeyPress(.escape) {
                guard !query.isEmpty else { return .ignored }
                query = ""
                return .handled
            }
            .onChange(of: query) { cursor = nil }
            .padding(.horizontal, KSpace.x3)
            .padding(.bottom, KSpace.x3)
            .background {
                Button("Search settings") { searching = true }
                    .keyboardShortcut(.find)
                    .opacity(0)
                    .accessibilityHidden(true)
            }
            if query.trimmingCharacters(in: .whitespaces).isEmpty {
                sections
            } else {
                results(found)
            }
        }
        .frame(maxHeight: .infinity, alignment: .top)
        .background(theme.panel)
    }

    private var sections: some View {
        KScrollView {
            VStack(alignment: .leading, spacing: KSpace.x4) {
                ForEach(SettingsTab.Group.allCases) { group in
                    VStack(alignment: .leading, spacing: 2) {
                        if let title = group.title {
                            KSectionLabel(title)
                                .padding(.horizontal, KSpace.x3)
                                .padding(.bottom, KSpace.x1)
                        }
                        ForEach(group.tabs, id: \.self) { item in row(item) }
                    }
                }
            }
            .padding(.horizontal, KSpace.x2)
            .padding(.bottom, KSpace.x3)
        }
        .kKeyboardList(ids: SettingsTab.allCases, selection: tab, focus: $focused, select: { tab = $0 }, activate: { tab = $0 })
    }

    private func row(_ item: SettingsTab) -> some View {
        KRow(isSelected: item == tab, isFocused: focused && item == tab, action: { tab = item }) {
            KIcon(item.glyph, size: .sm, color: item == tab ? theme.mark : theme.muted)
                .frame(width: 18)
            Text(item.title)
                .font(KFont.ui(13, item == tab ? .semibold : .medium))
                .foregroundStyle(theme.fg)
                .lineLimit(1)
        }
        .id(item)
        .accessibilityLabel(item.title)
    }

    @ViewBuilder private func results(_ found: [SettingsEntry]) -> some View {
        if found.isEmpty {
            VStack(alignment: .leading, spacing: KSpace.x1) {
                Text("No setting is called that").font(KFont.ui(13, .semibold)).foregroundStyle(theme.fg)
                KExplanation(String(localized: "Try another word, such as “iPhone” or “dark”."))
            }
            .padding(.horizontal, KSpace.x5)
        } else {
            KScrollView {
                VStack(spacing: 2) {
                    ForEach(found) { entry in
                        KRow(isSelected: entry.id == (cursor ?? found.first?.id), action: { show(entry) }) {
                            KIcon(entry.tab.glyph, size: .sm, color: theme.muted).frame(width: 18)
                            VStack(alignment: .leading, spacing: 1) {
                                Text(entry.title).font(KFont.ui(13, .medium)).foregroundStyle(theme.fg).lineLimit(2)
                                if entry.title != entry.tab.title {
                                    Text(entry.tab.title).font(KFont.ui(11)).foregroundStyle(theme.muted).lineLimit(1)
                                }
                            }
                        }
                    }
                }
                .padding(.horizontal, KSpace.x2)
                .padding(.bottom, KSpace.x3)
            }
        }
    }

    private func show(_ entry: SettingsEntry) {
        cursor = entry.id
        tab = entry.tab
        SettingsTarget.shared.show(entry)
    }
}

/// Settings > General: Knode Service, the space for agents and capture, and the knode command.
struct GeneralSettingsView: View {
    @Environment(ServiceMonitor.self) private var monitor
    @State private var installer = CommandLineToolInstaller()

    var body: some View {
        KSettingsPane {
            KSettingsSection(String(localized: "Knode Service")) {
                KSettingRow(String(localized: "Knode Service"), detail: serviceDetail) {
                    ServiceStatusChip(state: monitor.state)
                    if monitor.isRunning {
                        KButton(String(localized: "Stop"), icon: .stop, size: .small) { Task { await monitor.stopService() } }
                            .disabled(monitor.isBusy)
                    } else {
                        KButton(String(localized: "Start"), icon: .play, kind: .primary, size: .small) { Task { await monitor.startService() } }
                            .disabled(monitor.isBusy)
                    }
                }
                KHairline()
                KSettingToggle(String(localized: "Start at login"), detail: String(localized: "Knode Service starts when you log in, so agents can reach your spaces before you open the app."),
                               isOn: Binding(get: { monitor.runsAtLogin }, set: { on in Task { await monitor.setRunsAtLogin(on) } }))
                    .disabled(monitor.isBusy)
                if let error = monitor.errorMessage { KErrorText(error) }
            }

            KSettingsSection(String(localized: "Agents and capture")) {
                KSettingRow(String(localized: "Space for agents"), detail: String(localized: "Agents and capture write here, unless a folder of another space sends a conversation there.")) {
                    DefaultSpaceDropdown()
                        .frame(width: 210)
                }
            }

            KSettingsSection(String(localized: "Command line tool")) {
                KSettingRow(String(localized: "The knode command"), detail: String(localized: "With it, Claude Code, Codex and your terminal can use Knode.")) {
                    KButton(String(localized: "Uninstall"), icon: .delete, kind: .ghost, size: .small) { Task { await installer.uninstall() } }
                    KButton(String(localized: "Install"), icon: .terminal, size: .small) { Task { await installer.install() } }
                }
            }
        }
    }

    private var serviceDetail: String {
        switch monitor.state {
        case .checking: String(localized: "Checking whether it runs.")
        case .stopped: String(localized: "Agents reach your spaces through it. It is not running.")
        case .running(let status): ServiceMenu.summary(of: status).prefix(1).uppercased() + ServiceMenu.summary(of: status).dropFirst() + "."
        }
    }

    static var version: String {
        let info = Bundle.main.infoDictionary
        let short = info?["CFBundleShortVersionString"] as? String ?? "0"
        let build = info?["CFBundleVersion"] as? String
        return build.map { String(localized: "Version \(short) (\($0))") } ?? String(localized: "Version \(short)")
    }
}

/// Which space agents and capture write to: `default_space` in `config.toml`.
struct DefaultSpaceDropdown: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let spaces = model.sidebarSpaces.filter { !$0.isExample && !$0.isMissing }
        let current = spaces.first { $0.isDefault }?.url
        KDropdown(
            selection: Binding(get: { current }, set: { model.setDefaultSpace($0) }),
            options: [KOption<URL?>(nil, String(localized: "None"))] + spaces.map { item in KOption(Optional(item.url), item.icon.map { "\($0) \(item.name)" } ?? item.name) },
            size: .small
        )
        .onAppear { model.reloadDefaultSpace() }
    }
}

/// Whether Knode Service runs, as a chip.
struct ServiceStatusChip: View {
    var state: ServiceMonitor.State

    var body: some View {
        switch state {
        case .checking: KChip(String(localized: "Checking"))
        case .stopped: KChip(String(localized: "Stopped"))
        case .running: KChip(String(localized: "Running"), icon: .done, kind: .accent)
        }
    }
}
