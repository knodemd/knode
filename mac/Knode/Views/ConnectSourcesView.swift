import AppKit
import SwiftUI

/// Connect your things: every connector of this Mac as a big tile, one click from its Connect
/// sheet. Shown once after the first run, and from the welcome screen, the sidebar's Sources
/// button, Knode > Connect Your Things… and Settings > Sources.
struct ConnectSourcesSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(SourcesModel.self) private var sources
    @Environment(AgentsModel.self) private var agents
    @Environment(RecordingController.self) private var recorder
    @Environment(\.openWindow) private var openWindow
    @Environment(\.kOverlays) private var overlays
    @Environment(\.openSettings) private var openSettingsAction
    @State private var space: URL?
    @State private var showsGmailWays = false

    private var spaces: [SpaceItem] {
        model.writableSpaces
    }

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetTitle(kicker: String(localized: "Sources"), title: showsGmailWays ? String(localized: "Connect Gmail") : String(localized: "Connect your things"),
                        message: showsGmailWays ? nil : String(localized: "Pick an app. What is new in it comes into your space by itself."),
                        close: { model.sheet = nil })
            if spaces.isEmpty {
                KEmptyState(icon: .import, title: String(localized: "No spaces yet"), message: String(localized: "Create or open a space first: sources bring things into a space."))
            } else if showsGmailWays, let ways = ConnectSources.gmailWays(in: sources.sources) {
                GmailWaysView(ways: ways, connect: { connect($0, preset: $1) }, back: { showsGmailWays = false })
            } else {
                spaceRow
                if let space, agents.state == .loaded { SourceReadersRow(readers: ConnectSources.readers(of: space, among: agents.agents), usesPrivateSpace: usePrivateSpace) }
                if let space { FoundMemoryRow(space: space) }
                content
            }
            if let error = sources.errorMessage {
                KErrorText(error)
            }
            HStack(spacing: KSpace.x2) {
                Button("Manage in Settings") {
                    model.sheet = nil
                    SettingsTab.open(.sources, with: openSettingsAction)
                }
                .buttonStyle(KLinkButtonStyle(muted: true))
                Spacer()
                KButton(String(localized: "Done"), icon: .done, kind: .primary) { model.sheet = nil }
                    .keyboardShortcut(.defaultAction)
            }
        }
        .frame(width: 640)
        .task(id: space) {
            if space == nil { space = ConnectSources.initialSpace(spaces, selected: model.selectedSpaceURL) }
            await sources.select(space)
            await sources.watch()
        }
        .task { await agents.load() }
    }

    /// Goes to a space no agent reads, made now when there is none.
    private func usePrivateSpace() async {
        if let ready = ConnectSources.privateSpace(spaces, agents: agents.agents) {
            space = ready.url
            return
        }
        let before = Set(spaces.map(\.url))
        let folder = model.settings.spacesFolder
        await model.createSpace(named: ConnectSources.freeName(String(localized: "Private"), in: folder), in: folder)
        if let made = spaces.first(where: { !before.contains($0.url) }) { space = made.url }
    }

    private var spaceRow: some View {
        KSettingRow(String(localized: "Into"), detail: String(localized: "Each space has its own sources."), symbol: .glyph(.knode)) {
            KDropdown(selection: $space, options: spaces.map { item in
                KOption(Optional(item.url), item.icon.map { "\($0) \(item.name)" } ?? item.name)
            })
            .frame(width: 220)
        }
    }

    @ViewBuilder private var content: some View {
        switch sources.state {
        case .loading:
            HStack(spacing: KSpace.x2) { KSpinner(); KExplanation(String(localized: "Asking Knode Service")) }
                .frame(maxWidth: .infinity, minHeight: 120)
        case .serviceStopped:
            SourcesServiceStoppedNotice()
        case .loaded:
            let tiles = ConnectSources.tiles(sources.sources)
            if tiles.isEmpty {
                KExplanation(String(localized: "This version of Knode has no connectors yet."))
            } else {
                let granola = tiles.first { $0.id == ConnectSources.granola }
                KScrollView {
                    VStack(alignment: .leading, spacing: KSpace.x4) {
                        MeetingWays(granola: granola, record: recordMeeting, open: open)
                        SourceTilesGrid(tiles: tiles.filter { $0.id != ConnectSources.granola }, open: open)
                    }
                    .disabled(sources.isBusy)
                    .padding(2)
                }
                .frame(maxHeight: 420)
            }
        }
    }

    /// Asks for a recording in its own window, which says what it needs before anything starts.
    private func recordMeeting() {
        model.sheet = nil
        recorder.begin(.online(.allApps))
        RecordingWindow.show(openWindow)
    }

    private func open(_ source: SourceStatus) {
        switch ConnectSources.state(of: source) {
        case .comingSoon:
            return
        case .otherWays:
            showsGmailWays = true
        case .needsAccess where source.isConnected:
            if source.needsFullDiskAccess {
                sources.openURL(SourceConnectFlow.fullDiskAccessURL)
            } else {
                connect(source, signInAgain: source.needsSignIn)
            }
        default:
            connect(source)
        }
    }

    /// Opens a source's Connect sheet in place of this one, and comes back here once it closes.
    private func connect(_ source: SourceStatus, signInAgain: Bool = false, preset: SourceConnectPreset? = nil) {
        guard let flow = sources.connectFlow(for: source, signInAgain: signInAgain, preset: preset) else { return }
        overlays?.afterConnectingSource = { [model] in model.showConnectSources() }
        model.sheet = nil
        overlays?.connectingSource = flow
    }
}

/// Which agents will read what a source brings into the chosen space, and a private space instead.
struct SourceReadersRow: View {
    let readers: [String]
    let usesPrivateSpace: () async -> Void
    @State private var isBusy = false

    var body: some View {
        if readers.isEmpty {
            KPoints([.init(.private, String(localized: "No AI reads this space")), .init(.show, String(localized: "Knode only reads your apps")), .init(.cloud, String(localized: "Nothing of yours goes to us"))])
        } else {
            KSettingRow(String(localized: "Who will read it"),
                        detail: String(localized: "\(readers.formatted(.list(type: .and))), also the mail and chats you bring in."), symbol: .glyph(.people)) {
                KButton(String(localized: "Use a private space"), size: .small) {
                    isBusy = true
                    Task {
                        await usesPrivateSpace()
                        isBusy = false
                    }
                }
                .disabled(isBusy)
            }
        }
    }
}

/// The two ways to have meetings in a space: recorded by Knode, or by Granola and brought in.
struct MeetingWays: View {
    /// `nil` when the service that runs has no Granola connector.
    let granola: SourceStatus?
    let record: () -> Void
    let open: (SourceStatus) -> Void
    @Environment(RecordingController.self) private var recorder

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            Text("Your meetings").font(KFont.ui(13, .semibold))
            HStack(alignment: .top, spacing: KSpace.x3) {
                way(title: String(localized: "Record with Knode"),
                    detail: String(localized: "Calls and talks in person, written down and summarised on this Mac.")) {
                    KIcon(.record, size: .md)
                } action: {
                    KButton(String(localized: "Record Meeting…"), icon: .record, size: .small, action: record)
                        .disabled(!recorder.commandState.canStart)
                }
                if let granola {
                    way(title: String(localized: "Keep using Granola"),
                        detail: String(localized: "With its summary and transcript. Needs Granola Business or Enterprise.")) {
                        SourceIcon(sourceID: granola.id, size: 24)
                    } action: {
                        switch ConnectSources.state(of: granola) {
                        case .connected:
                            KButton(String(localized: "Connected"), icon: .done, size: .small) { open(granola) }
                        case .needsAccess:
                            KButton(String(localized: "Needs access"), size: .small) { open(granola) }
                        default:
                            KButton(String(localized: "Connect Granola"), icon: .connect, size: .small) { open(granola) }
                        }
                    }
                }
            }
            .fixedSize(horizontal: false, vertical: true)
        }
    }

    private func way(title: String, detail: String, @ViewBuilder icon: () -> some View, @ViewBuilder action: () -> some View) -> some View {
        KCard(padding: KSpace.x4) {
            VStack(alignment: .leading, spacing: KSpace.x2) {
                HStack(spacing: KSpace.x2) {
                    icon().frame(width: 24, height: 24)
                    Text(title).font(KFont.ui(13, .semibold))
                }
                KExplanation(detail)
                Spacer(minLength: 0)
                action()
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        }
    }
}

/// The tiles of Connect your things, as many in a row as fit.
struct SourceTilesGrid: View {
    let tiles: [SourceStatus]
    let open: (SourceStatus) -> Void

    var body: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 190), spacing: KSpace.x3)], spacing: KSpace.x3) {
            ForEach(tiles) { source in
                SourceTile(source: source, state: ConnectSources.state(of: source)) { open(source) }
            }
        }
    }
}

/// One source in Connect your things: its app's icon, its name, what it brings and its state.
private struct SourceTile: View {
    let source: SourceStatus
    let state: SourceTileState
    let action: () -> Void
    @Environment(\.kTheme) private var theme
    @Environment(\.isEnabled) private var isEnabled
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            VStack(alignment: .leading, spacing: KSpace.x2) {
                HStack(alignment: .top) {
                    SourceIcon(sourceID: source.id, size: 44)
                    Spacer(minLength: KSpace.x2)
                    chip.fixedSize().layoutPriority(1)
                }
                Text(source.name).font(KFont.ui(15, .semibold)).foregroundStyle(theme.fg).lineLimit(1)
                Text(detail).font(KFont.ui(12)).foregroundStyle(theme.muted)
                    .lineLimit(3, reservesSpace: true)
                    .multilineTextAlignment(.leading)
            }
            .padding(KSpace.x4)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: KRadius.card, style: .continuous)
                .fill(hovering && state.isEnabled && isEnabled ? theme.highlight : theme.panel))
            .overlay(RoundedRectangle(cornerRadius: KRadius.card, style: .continuous)
                .strokeBorder(hovering && state.isEnabled ? theme.indigo.opacity(0.6) : theme.line))
            .opacity(state.isEnabled ? 1 : 0.6)
            .contentShape(RoundedRectangle(cornerRadius: KRadius.card, style: .continuous))
        }
        .buttonStyle(.plain)
        .disabled(!state.isEnabled)
        .onHover { hovering = $0 }
        .kTooltip(tooltip)
        .accessibilityLabel("\(source.name), \(state.label)")
        .accessibilityHint(detail)
    }

    private var detail: String {
        switch state {
        case .comingSoon: String(localized: "Coming soon. Not available in this build of Knode.")
        case .needsAccess where !source.isConnected: String(localized: "\(source.reads). Knode asks for access first.")
        default: source.reads
        }
    }

    private var tooltip: String {
        switch state {
        case .comingSoon(let reason): SourceText.sentence(reason)
        case .otherWays: String(localized: "Read Gmail through Apple Mail, or with an app password")
        case .connected: String(localized: "Choose what it reads")
        default: String(localized: "Connect \(source.name)")
        }
    }

    @ViewBuilder private var chip: some View {
        switch state {
        case .connected: KChip(state.label, icon: .done, kind: .accent)
        case .needsAccess: KChip(state.label, kind: .solid)
        case .comingSoon: KChip(state.label)
        case .connect, .otherWays: KChip(state.label, icon: .connect)
        }
    }
}

/// The other ways to read Gmail over Settings, for the space chosen there.
struct GmailWaysSheet: View {
    let ways: ConnectSources.GmailWays
    let overlays: KOverlays
    @Environment(SourcesModel.self) private var sources

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetTitle(kicker: String(localized: "Sources"), title: String(localized: "Connect Gmail"), close: { overlays.gmailWays = nil })
            GmailWaysView(ways: ways, connect: { source, preset in
                overlays.gmailWays = nil
                overlays.connectingSource = sources.connectFlow(for: source, preset: preset)
            }, back: nil)
        }
    }
}

/// Gmail in a build without Sign in with Google: Apple Mail first, then an app password.
private struct GmailWaysView: View {
    let ways: ConnectSources.GmailWays
    let connect: (SourceStatus, SourceConnectPreset?) -> Void
    /// Nil where there is no list to go back to.
    let back: (() -> Void)?
    @Environment(SourcesModel.self) private var sources
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x4) {
            HStack(spacing: KSpace.x3) {
                SourceIcon(sourceID: ConnectSources.gmail, size: 36)
                KExplanation(String(localized: "This version can’t sign in with Google yet. Read the same mail another way, on this Mac."))
            }
            if let appleMail = ways.appleMail {
                way(number: 1, title: String(localized: "Use Apple Mail"), glyph: .mail) {
                    switch appleMail {
                    case .connect:
                        KExplanation(String(localized: "Knode reads the Gmail account you have in Mail."))
                        KButton(String(localized: "Connect Apple Mail"), icon: .connect, kind: .primary, size: .small) { connectSource(ConnectSources.appleMail) }
                    case .addAccount:
                        KExplanation(String(localized: "Add your account first: Mail > Add Account > Google."))
                        HStack(spacing: KSpace.x2) {
                            KButton(String(localized: "Open Mail"), icon: .mail, kind: .primary, size: .small) { openMail() }
                            KButton(String(localized: "Connect Apple Mail"), icon: .connect, size: .small) { connectSource(ConnectSources.appleMail) }
                        }
                    }
                }
            }
            if ways.appPassword {
                way(number: ways.appleMail == nil ? 1 : 2, title: String(localized: "Use an app password"), glyph: .key) {
                    KExplanation(String(localized: "Google makes a password only for Knode. It takes a minute, step by step."))
                    KButton(String(localized: "Use an app password"), icon: .key, size: .small) {
                        connectSource(ConnectSources.imap, preset: .gmailAppPassword)
                    }
                }
            }
            if let back {
                Button(action: back) {
                    HStack(spacing: KSpace.x1) { KIcon(.back, size: .xs); Text("All sources") }
                }
                .buttonStyle(KLinkButtonStyle(muted: true))
            }
        }
    }

    private func way<Content: View>(number: Int, title: String, glyph: KGlyph, @ViewBuilder content: () -> Content) -> some View {
        KCard(padding: KSpace.x4) {
            VStack(alignment: .leading, spacing: KSpace.x2) {
                HStack(spacing: KSpace.x2) {
                    KTile(glyph, size: 28)
                    Text(title).font(KFont.ui(14, .semibold))
                    if number == 1 { Spacer(minLength: 0); KChip(String(localized: "Recommended"), kind: .accent) }
                }
                content()
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func connectSource(_ id: String, preset: SourceConnectPreset? = nil) {
        guard let source = sources.sources.first(where: { $0.id == id }) else { return }
        connect(source, preset)
    }

    private func openMail() {
        if let mail = NSWorkspace.shared.urlForApplication(withBundleIdentifier: "com.apple.mail") {
            sources.openURL(mail)
        }
    }
}

/// Connect…, in Settings > Sources: Connect your things, in the main window.
struct ConnectSourcesButton: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        KButton(String(localized: "Connect…"), icon: .connect, kind: .primary, size: .small) {
            model.showConnectSources()
            openWindow(id: "main")
            NSApp.activate()
        }
        .disabled(!model.canShowConnectSources)
        .kTooltip(String(localized: "Connect your mail, chats and other apps, as big tiles"))
    }
}
