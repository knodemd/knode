import AppKit
import SwiftUI

/// Settings > Sources: what brings things into a space. Connectors keep running in Knode Service
/// and bring in what is new (a chat app, a mail store); importers run once on an export. Each
/// space has its own: choose one, then connect, pause, run or disconnect each connector.
struct SourcesSettingsView: View {
    @Environment(SourcesModel.self) private var sources
    @Environment(AppModel.self) private var model
    @State private var selection: URL?

    private var spaces: [SpaceItem] {
        model.sidebarSpaces.filter { !$0.isExample && !$0.isMissing }
    }

    var body: some View {
        Group {
            if spaces.isEmpty {
                KEmptyState(icon: .import, title: String(localized: "No spaces"), message: String(localized: "Create or open a space to connect sources to it."))
            } else {
                KSettingsPane {
                    KSettingRow(String(localized: "Space"), detail: String(localized: "Each space has its own sources."), symbol: .glyph(.knode)) {
                        KDropdown(selection: $selection, options: spaces.map { item in
                            KOption(Optional(item.url), item.icon.map { "\($0) \(item.name)" } ?? item.name)
                        })
                        .frame(width: 220)
                    }
                    .padding(.horizontal, KSpace.x1)
                    switch sources.state {
                    case .loading:
                        HStack(spacing: KSpace.x2) { KSpinner(); KExplanation(String(localized: "Asking Knode Service")) }
                    case .serviceStopped:
                        SourcesServiceStoppedNotice()
                    case .loaded:
                        SourcesSections(spaceName: spaceName)
                    }
                    if let error = sources.errorMessage {
                        KErrorText(error)
                    }
                }
            }
        }
        .task(id: selection) {
            if selection == nil {
                selection = model.selectedSpaceURL.flatMap { url in spaces.first { $0.url == url }?.url } ?? spaces.first?.url
            }
            await sources.select(selection)
            await sources.watch()
        }
    }

    private var spaceName: String {
        spaces.first { $0.url == selection }?.name ?? selection?.deletingPathExtension().lastPathComponent ?? ""
    }
}

/// The connectors, each in its own card, then the importers.
private struct SourcesSections: View {
    @Environment(SourcesModel.self) private var sources
    @Environment(\.kOverlays) private var overlays
    let spaceName: String

    var body: some View {
        let connected = sources.connectors.filter(\.isConnected), others = sources.connectors.filter { !$0.isConnected }
        KSettingsSection(String(localized: "Connectors")) {
            KFlow([
                .init([.source("apple-mail"), .source("messages"), .source("calendar")], String(localized: "Your apps")),
                .init(.private, String(localized: "Read on this Mac")),
                .init(.knode, spaceName, isFilled: true),
            ])
            if sources.connectors.isEmpty {
                KHairline()
                KExplanation(String(localized: "This version of Knode has no connectors yet."))
            } else {
                KPoints([.init(.refresh, String(localized: "What is new comes in by itself")), .init(.show, String(localized: "Knode only reads")), .init(.cloud, String(localized: "Nothing of yours goes to us"))])
            }
        }
        ForEach(connected) { source in
            SourceCard(source: source, spaceName: spaceName)
        }
        if !others.isEmpty {
            VStack(alignment: .leading, spacing: KSpace.x2) {
                KSectionLabel(connected.isEmpty ? String(localized: "Connect one") : String(localized: "Connect more")).padding(.horizontal, KSpace.x1)
                SourceTilesGrid(tiles: others) { source in
                    if ConnectSources.state(of: source) == .otherWays {
                        overlays?.gmailWays = ConnectSources.gmailWays(in: sources.sources)
                    } else {
                        overlays?.connectingSource = sources.connectFlow(for: source)
                    }
                }
                .disabled(sources.isBusy)
            }
        }
        if !sources.importers.isEmpty {
            KSettingsSection(String(localized: "Importers")) {
                KExplanation(String(localized: "For an export you already have. Run knode import with it, once or again: only what is new comes in."))
                ForEach(sources.importers) { source in
                    KHairline()
                    HStack(spacing: KSpace.x3) {
                        SourceIcon(sourceID: source.id, size: 28)
                        KSettingRow(source.name, detail: source.reads) {
                            KChip(SourceText.state(.importer), icon: .import)
                        }
                    }
                }
            }
        }
    }
}

/// One connector: what it reads and needs, what it did, and its actions.
struct SourceCard: View {
    @Environment(SourcesModel.self) private var sources
    @Environment(\.kOverlays) private var overlays
    let source: SourceStatus
    let spaceName: String

    var body: some View {
        KCard(highlighted: source.state == .needsUpdate, padding: KSpace.x4) {
            VStack(alignment: .leading, spacing: KSpace.x3) {
                content
            }
        }
    }

    @ViewBuilder private var content: some View {
        SourceHeader(source: source)
        SourceFacts(source: source)
        SourceNotice(source: source, spaceName: spaceName)
        if source.needsSignIn, let account = sources.account(of: source) {
            KHairline()
            SourceAccountRow(source: source, account: account)
        }
        KHairline()
        if source.isConnected {
            KSettingToggle(String(localized: "On in \(spaceName)"),
                           detail: source.isOn ? nil : String(localized: "Paused: nothing new comes in."),
                           isOn: Binding(get: { source.isOn }, set: { on in Task { await sources.setOn(on, for: source) } }))
                .disabled(sources.isBusy || source.state == .unavailable)
            if source.media {
                KHairline()
                SourceMediaLimitRow(source: source)
            }
            if sources.contactNames.supports(source) {
                KHairline()
                ContactNamesToggle(isOn: sources.contactNames.isOn) { on in await sources.setNamesFromContacts(on) }
                    .disabled(sources.isBusy || sources.contactNames.isBusy)
            }
            if source.id == CalendarWire.source, let space = sources.space {
                KHairline()
                CalendarOptionsRows(space: space)
            }
            if source.id == PhotosLibraryWire.source, let space = sources.space {
                KHairline()
                PhotosLibraryOptionsRows(space: space)
            }
            KHairline()
            HStack(spacing: KSpace.x2) {
                KButton(String(localized: "Run now"), icon: .refresh, size: .small) { Task { await sources.run(source) } }
                    .disabled(sources.isBusy || !source.isOn || source.state == .running || source.state == .unavailable)
                    .kTooltip(String(localized: "Bring in what is new now, without waiting"))
                KButton(String(localized: "Choose \(SourceText.containers(source.container))"), icon: .filter, size: .small) { open() }
                    .disabled(sources.isBusy || source.state == .unavailable)
                Spacer()
                KButton(String(localized: "Disconnect"), icon: .close, kind: .destructive, size: .small) { confirmDisconnect() }
                    .disabled(sources.isBusy)
            }
        } else {
            HStack {
                if source.state == .unavailable {
                    KExplanation(String(localized: "This Mac has no such connector."))
                }
                Spacer()
                KButton(String(localized: "Connect"), icon: .connect, kind: .primary, size: .small) { open() }
                    .disabled(sources.isBusy || source.state == .unavailable)
            }
        }
    }

    private func open(signInAgain: Bool = false) {
        overlays?.connectingSource = sources.connectFlow(for: source, signInAgain: signInAgain)
    }

    private func confirmDisconnect() {
        let secrets = source.needsSignIn
            ? " " + String(localized: "When no space uses it, its sign-in leaves your Keychain.")
            : ""
        overlays?.confirmation = KConfirmation(
            title: String(localized: "Disconnect \(source.name)?"),
            message: String(localized: "Nothing new comes into \(spaceName). What it brought in stays.") + secrets,
            confirmTitle: String(localized: "Disconnect"),
            isDestructive: true,
            confirmIcon: .close
        ) { [sources] in Task { await sources.disconnect(source) } }
    }
}

/// The largest photo or file a connected source downloads, changed later from Settings.
private struct SourceMediaLimitRow: View {
    @Environment(SourcesModel.self) private var sources
    let source: SourceStatus
    @State private var text = ""

    var body: some View {
        KSettingRow(String(localized: "Largest file to download"),
                    detail: String(localized: "In MB. 0 for none, empty for the usual size. Larger ones are named in the text.")) {
            HStack(spacing: KSpace.x2) {
                KTextField(String(localized: "Default"), text: $text, size: .small) { apply() }
                    .frame(width: 90)
                KButton(String(localized: "Apply"), size: .small) { apply() }
                    .disabled(sources.isBusy || MediaLimit(text).map { $0.megabytes == source.setting?.mediaMaxMB } ?? false)
            }
        }
        .onAppear { text = MediaLimit.text(source.setting?.mediaMaxMB) }
        .onChange(of: source.setting?.mediaMaxMB) { _, new in text = MediaLimit.text(new) }
    }

    private func apply() {
        Task { await sources.setMediaLimit(text, for: source) }
    }
}

/// The top of a source's card: its app's icon, its name, its state and what it reads.
struct SourceHeader: View {
    let source: SourceStatus
    @Environment(\.kTheme) private var theme

    var body: some View {
        HStack(alignment: .center, spacing: KSpace.x3) {
            SourceIcon(sourceID: source.id, size: 36)
            VStack(alignment: .leading, spacing: 2) {
                Text(source.name).font(KFont.ui(15, .semibold)).foregroundStyle(theme.fg).lineLimit(1)
                Text(source.reads).font(KFont.ui(12)).foregroundStyle(theme.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            SourceStateChip(state: source.state)
        }
        .accessibilityElement(children: .combine)
    }
}

/// What a connector needs and what it did, in small labelled columns.
private struct SourceFacts: View {
    let source: SourceStatus
    @Environment(\.kTheme) private var theme

    var body: some View {
        HStack(alignment: .top, spacing: KSpace.x6) {
            fact(String(localized: "Needs"), source.permissions.isEmpty ? String(localized: "Nothing") : source.permissions.map(SourceText.permission).joined(separator: ", "))
            if let setting = source.setting {
                fact(String(localized: "History"), setting.history == .fromToday
                    ? String(localized: "From \(Date(unixMilliseconds: setting.since).formatted(.dateTime.day().month(.abbreviated)))")
                    : SourceText.history(.everything))
                if source.media { fact(String(localized: "Largest file"), MediaLimit.words(setting.mediaMaxMB)) }
                fact(String(localized: "Last run"), source.lastRun.map { Date(unixMilliseconds: $0).formatted(.relative(presentation: .named)) } ?? String(localized: "Not yet"))
                fact(String(localized: "Items"), SourceText.items(source.items), detail: source.lastRun == nil ? nil : String(localized: "\(source.lastItems) last time"))
            }
            Spacer(minLength: 0)
        }
    }

    private func fact(_ label: String, _ value: String, detail: String? = nil) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(label).kLineStyle(10).foregroundStyle(theme.muted)
            Text(value).font(KFont.ui(13)).foregroundStyle(theme.fg).fixedSize(horizontal: false, vertical: true)
            if let detail { Text(detail).font(KFont.ui(11)).foregroundStyle(theme.muted) }
        }
    }
}

/// What the person should know about a connector's state: it needs an update, a permission or a
/// sign-in, it failed, or it cannot run here.
private struct SourceNotice: View {
    @Environment(SourcesModel.self) private var sources
    @Environment(\.kOverlays) private var overlays
    let source: SourceStatus
    let spaceName: String

    var body: some View {
        switch source.state {
        case .needsUpdate:
            KBanner(.error, title: String(localized: "Needs an update"),
                    message: String(localized: "\(source.name) changed how it keeps its data. Update Knode to go on. What came in before stays.") + detail)
        case .needsAttention:
            KBanner(.warning, title: String(localized: "Needs your attention"),
                    message: attention, actionsBelow: true) {
                HStack(spacing: KSpace.x2) {
                    if sources.restartGivesAccess(to: source) {
                        KButton(String(localized: "Restart Knode Service"), icon: .play, size: .small) { Task { await sources.restartForAccess(source) } }
                            .disabled(sources.isBusy)
                    } else if source.needsFullDiskAccess {
                        KButton(String(localized: "Open Full Disk Access"), icon: .settings, size: .small) { sources.openURL(SourceConnectFlow.fullDiskAccessURL) }
                    }
                    if source.needsSignIn, sources.signIns.flow(for: source) != nil {
                        KButton(String(localized: "Sign in again"), icon: .connect, size: .small) {
                            overlays?.connectingSource = sources.connectFlow(for: source, signInAgain: true)
                        }
                    }
                }
            }
        case .failing:
            if let error = source.lastError {
                KErrorText(CoreText.sourceError(error, of: source.id) + " " + String(localized: "It tries again later."))
            }
        case .stopped:
            KBanner(.info, title: String(localized: "Stopped on this Mac"),
                    message: String(localized: "Sources or capture is off in Knode’s config.toml."))
        case .unavailable:
            KBanner(.info, title: String(localized: "Not on this Mac"),
                    message: String(localized: "Another device has it connected to \(spaceName). This Mac can’t run it."))
        default:
            EmptyView()
        }
    }

    private var attention: String {
        if sources.restartGivesAccess(to: source) {
            return String(localized: "Knode has Full Disk Access, but another program started Knode Service, and macOS looks at the access of that one. Restart it from here.")
        }
        return source.lastError.map { CoreText.sourceError($0, of: source.id) } ?? String(localized: "A permission or a sign-in is missing.")
    }

    private var detail: String {
        guard let error = source.lastError, !error.message.isEmpty else { return "" }
        return " " + CoreText.sourceError(error, of: source.id)
    }

    static func sentence(_ text: String) -> String {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let first = trimmed.first else { return trimmed }
        let capital = first.uppercased() + trimmed.dropFirst()
        return capital.hasSuffix(".") ? capital : capital + "."
    }
}

/// The state of a source, as a chip.
struct SourceStateChip: View {
    var state: SourceState

    var body: some View {
        switch state {
        case .idle: KChip(SourceText.state(state), icon: .done, kind: .accent)
        case .running: HStack(spacing: KSpace.x2) { KSpinner(size: 12); KChip(SourceText.state(state), kind: .accent) }
        case .needsUpdate, .needsAttention, .failing: KChip(SourceText.state(state), icon: .warning, kind: .solid)
        default: KChip(SourceText.state(state))
        }
    }
}

/// Connectors run in Knode Service.
struct SourcesServiceStoppedNotice: View {
    @Environment(SourcesModel.self) private var sources

    var body: some View {
        KBanner(.warning, title: String(localized: "Knode Service is not running"),
                message: String(localized: "Start it to see your sources and bring in what is new."), actions: {
            KButton(String(localized: "Start"), icon: .play, kind: .primary, size: .small) {
                Task { await sources.startServiceAndLoad() }
            }
            .disabled(sources.isBusy)
        })
    }
}

// MARK: - Connect sheet

/// Connects a source step by step, or changes what a connected one reads.
struct ConnectSourceSheet: View {
    @Bindable var flow: SourceConnectFlow
    let close: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            HStack(alignment: .top, spacing: KSpace.x4) {
                SourceIcon(sourceID: flow.source.id, size: 44)
                KSheetTitle(kicker: flow.isManaging ? String(localized: "What it reads") : String(localized: "Connect a source"), title: flow.source.name,
                            message: flow.source.reads, close: cancel)
            }
            if !flow.isManaging {
                KStepsBar(steps: flow.steps, current: flow.stepIndex)
            }
            switch flow.step {
            case .fullDiskAccess: FullDiskAccessStep(flow: flow)
            case .checkingSignIn:
                HStack(spacing: KSpace.x2) { KSpinner(); KExplanation(String(localized: "Checking whether \(flow.source.name) is signed in")) }
            case .signIn(let step): SignInStepView(flow: flow, step: step)
            case .history: HistoryStep(flow: flow)
            case .containers: ContainersStep(flow: flow)
            }
            if let error = flow.errorMessage {
                KErrorText(error)
            }
            footer
        }
        .task { await flow.begin() }
        .onChange(of: flow.isFinished) { _, finished in if finished { close() } }
        // Back from System Settings once the access is given, to see the sheet go on.
        .onChange(of: flow.accessWatch) { _, watch in if watch == .granted { NSApp.activate() } }
        .onDisappear { flow.cancel() }
    }

    /// Closes without starting: a source this sheet connected stays connected, paused, until
    /// the person starts it from its card.
    private func cancel() {
        flow.cancel()
        close()
    }

    @ViewBuilder private var footer: some View {
        HStack(spacing: KSpace.x2) {
            if case .signIn(let step) = flow.step, step.browserURL != nil {
                KButton(String(localized: "Open the page again"), icon: .web, kind: .ghost) { flow.openBrowser() }
            }
            Spacer()
            if flow.isBusy { KSpinner() }
            switch flow.step {
            case .fullDiskAccess:
                KButton(String(localized: "Cancel"), icon: .close, action: cancel)
                primary(String(localized: "Continue"), icon: .forward, disabled: flow.isBusy) { Task { await flow.continueFromFullDiskAccess() } }
            case .checkingSignIn:
                KButton(String(localized: "Cancel"), icon: .close, action: cancel)
            case .signIn(let step) where step.browserURL != nil:
                KButton(String(localized: "Cancel"), icon: .close, action: cancel)
            case .signIn(let step):
                KButton(String(localized: "Cancel"), icon: .close, action: cancel)
                primary(step.continueTitle, icon: .forward, disabled: flow.isBusy || !step.isComplete(flow.values)) {
                    Task { await flow.submitSignIn() }
                }
            case .history:
                KButton(String(localized: "Cancel"), icon: .close, action: cancel)
                primary(String(localized: "Connect"), icon: .connect, disabled: flow.isBusy || !flow.isMediaLimitValid) { Task { await flow.connect() } }
            case .containers:
                if !flow.isManaging {
                    KButton(String(localized: "Start later"), icon: .history, action: cancel)
                }
                primary(flow.isManaging ? String(localized: "Done") : String(localized: "Start"), icon: flow.isManaging ? .done : .play, disabled: flow.isBusy) {
                    Task { await flow.finish() }
                }
            }
        }
    }

    private func primary(_ title: String, icon: KGlyph, disabled: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) { HStack(spacing: 8) { KIcon(icon, size: .sm); Text(title) } }
            .buttonStyle(KButtonStyle(kind: .primary))
            .keyboardShortcut(.defaultAction)
            .disabled(disabled)
    }
}

/// Full Disk Access: why it is needed, the pane of System Settings where it is turned on, a
/// picture of what to turn on, and, while it shows, a check every second that goes on by itself
/// once Knode can read the source.
private struct FullDiskAccessStep: View {
    let flow: SourceConnectFlow
    @Environment(\.kTheme) private var theme

    var body: some View {
        KCard(padding: KSpace.x4) {
            VStack(alignment: .leading, spacing: KSpace.x3) {
                HStack(alignment: .top, spacing: KSpace.x5) {
                    VStack(alignment: .leading, spacing: 0) {
                        KStep(1, String(localized: "Open Full Disk Access"), detail: String(localized: "macOS asks for it to read \(flow.source.name).")) {
                            KButton(String(localized: "Open System Settings"), icon: .settings, kind: .primary, size: .small) { flow.openFullDiskAccess() }
                        }
                        KStep(2, String(localized: "Turn on Knode"), detail: String(localized: "Not in the list? Add it with +, from Applications."))
                        KStep(3, flow.canWatchAccess ? String(localized: "That’s it") : String(localized: "Come back here"),
                              detail: flow.canWatchAccess ? String(localized: "This sheet goes on by itself.") : nil, isDone: flow.accessWatch == .granted, isLast: true)
                    }
                    FullDiskAccessPicture()
                }
                KPoints([.init(.show, String(localized: "Knode only reads")), .init(.private, String(localized: "It stays on this Mac"))])
                HStack(spacing: KSpace.x2) {
                    switch flow.accessWatch {
                    case .waiting:
                        KSpinner(size: 12)
                        KExplanation(String(localized: "Waiting for access"), size: 11)
                    case .restartingService:
                        KSpinner(size: 12)
                        KExplanation(String(localized: "Restarting Knode Service so it sees the access"), size: 11)
                    case .granted:
                        KIcon(.done, size: .xs)
                        KExplanation(String(localized: "Access given"), size: 11)
                    case .idle:
                        EmptyView()
                    }
                }
            }
        }
        .task { await flow.watchFullDiskAccess() }
    }
}

/// A small picture of the Full Disk Access list of System Settings, with Knode's switch turning
/// on: what to look for there. Still when Reduce Motion is on.
private struct FullDiskAccessPicture: View {
    @Environment(\.kTheme) private var theme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var on = false

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Full Disk Access").font(KFont.ui(10, .semibold)).foregroundStyle(theme.muted)
            HStack(spacing: 6) {
                Image(nsImage: NSApp.applicationIconImage).resizable().frame(width: 18, height: 18)
                Text("Knode").font(KFont.ui(11, .medium)).foregroundStyle(theme.fg)
                Spacer(minLength: KSpace.x2)
                Capsule()
                    .fill(on ? Color.accentColor : theme.line)
                    .frame(width: 26, height: 15)
                    .overlay(alignment: on ? .trailing : .leading) {
                        Circle().fill(.white).padding(2).shadow(radius: 0.5)
                    }
            }
            .padding(6)
            .background(RoundedRectangle(cornerRadius: 6).fill(theme.highlight))
            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(theme.indigo.opacity(0.7), lineWidth: 1))
            HStack(spacing: 6) {
                RoundedRectangle(cornerRadius: 4).fill(theme.line).frame(width: 18, height: 18)
                RoundedRectangle(cornerRadius: 2).fill(theme.line).frame(width: 48, height: 6)
                Spacer(minLength: KSpace.x2)
                Capsule().fill(theme.line).frame(width: 26, height: 15)
            }
            .padding(.horizontal, 6)
            .opacity(0.6)
        }
        .padding(KSpace.x2)
        .frame(width: 170)
        .background(RoundedRectangle(cornerRadius: KRadius.small, style: .continuous).fill(theme.bg))
        .overlay(RoundedRectangle(cornerRadius: KRadius.small, style: .continuous).strokeBorder(theme.line))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("In the list, turn on the switch beside Knode")
        .task {
            guard !reduceMotion else { on = true; return }
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(1.2))
                withAnimation(.easeInOut(duration: 0.25)) { on.toggle() }
            }
        }
    }
}

/// One step of a connector's own sign-in: its fields, or a page to open in the browser.
private struct SignInStepView: View {
    @Bindable var flow: SourceConnectFlow
    let step: SourceSignInStep

    var body: some View {
        KCard(padding: KSpace.x4) {
            VStack(alignment: .leading, spacing: KSpace.x3) {
                if let preset = flow.preset, preset.stepID == step.id {
                    SourcePresetGuide(preset: preset) { flow.openPresetLink() }
                    KHairline()
                }
                Text(step.title).font(KFont.ui(13, .semibold))
                if let message = step.message { KExplanation(message) }
                if step.browserURL != nil {
                    HStack(spacing: KSpace.x2) {
                        if flow.isWaitingForBrowser { KSpinner(size: 12) }
                        KExplanation(flow.isWaitingForBrowser ? String(localized: "Waiting for you to sign in in the browser") : String(localized: "Open the page again to try once more."))
                    }
                }
                ForEach(step.fields) { field in
                    VStack(alignment: .leading, spacing: KSpace.x1) {
                        Text(field.label).kLineStyle(10)
                        let text = Binding(get: { flow.values[field.id] ?? "" }, set: { flow.values[field.id] = $0 })
                        if field.isSecret {
                            KSecureField(field.placeholder, text: text) { Task { await flow.submitSignIn() } }
                        } else {
                            KTextField(field.placeholder, text: text, mono: field.isCode) { Task { await flow.submitSignIn() } }
                        }
                    }
                }
                if !step.fields.isEmpty {
                    KExplanation(String(localized: "Kept in your Keychain, on this Mac."), size: 11)
                }
            }
        }
    }
}

/// The steps of a guided way to connect, such as making a Gmail app password, with a button to
/// the page where it is done.
private struct SourcePresetGuide: View {
    let preset: SourceConnectPreset
    let open: () -> Void
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            Text(preset.title).font(KFont.ui(13, .semibold))
            ForEach(Array(preset.steps.enumerated()), id: \.offset) { index, text in
                HStack(spacing: KSpace.x3) {
                    KStepNumber(number: index + 1)
                    Text(text).font(KFont.ui(13)).foregroundStyle(theme.fg).fixedSize(horizontal: false, vertical: true)
                }
            }
            KButton(preset.linkTitle, icon: .web, kind: .primary, size: .small, action: open)
        }
    }
}

/// A field whose text is hidden as it is typed, such as a password.
struct KSecureField: View {
    var placeholder: String
    @Binding var text: String
    var onSubmit: () -> Void = {}
    @Environment(\.kTheme) private var theme
    @FocusState private var focused: Bool

    init(_ placeholder: String, text: Binding<String>, onSubmit: @escaping () -> Void = {}) {
        self.placeholder = placeholder
        self._text = text
        self.onSubmit = onSubmit
    }

    var body: some View {
        KFieldBox(focused: focused) {
            KIcon(.private, size: .sm, color: theme.muted)
            SecureField("", text: $text, prompt: Text(placeholder).foregroundStyle(theme.muted))
                .textFieldStyle(.plain)
                .font(KFont.ui(13))
                .foregroundStyle(theme.fg)
                .focused($focused)
                .onSubmit(onSubmit)
                .accessibilityLabel(placeholder)
        }
        .onTapGesture { focused = true }
    }
}

/// From today or everything, chosen once.
private struct HistoryStep: View {
    @Bindable var flow: SourceConnectFlow

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x3) {
            Text("What should it bring in?").font(KFont.ui(13, .semibold))
            KChoices {
                KChoiceCard(symbol: .glyph(.calendar), title: String(localized: "From today"), detail: String(localized: "Only what is new."),
                            badge: String(localized: "Recommended"), isSelected: flow.history == .fromToday) { flow.history = .fromToday }
                KChoiceCard(symbol: .glyph(.archive), title: String(localized: "Everything"), detail: String(localized: "All that \(flow.source.name) has. It can take a while."),
                            isSelected: flow.history == .everything) { flow.history = .everything }
            }
            KExplanation(String(localized: "To change it later, disconnect and connect again."))
            if flow.offersMediaLimit {
                VStack(alignment: .leading, spacing: KSpace.x2) {
                    Text("Largest file to download").font(KFont.ui(13, .semibold))
                    HStack(spacing: KSpace.x2) {
                        KTextField(String(localized: "Default"), text: $flow.mediaLimit) { Task { await flow.connect() } }
                            .frame(width: 110)
                        Text("MB").font(KFont.ui(13))
                    }
                    KExplanation(String(localized: "0 for none, empty for the usual size. Larger ones are named in the text."))
                }
            }
            if let names = flow.contactNames {
                KCard(padding: KSpace.x2) {
                    ContactNamesToggle(isOn: names.isOn) { on in await flow.setNamesFromContacts(on) }
                        .disabled(flow.isBusy || names.isBusy)
                }
            }
        }
    }
}

/// Names from Contacts instead of phone numbers and email addresses, for Messages.
struct ContactNamesToggle: View {
    var isOn: Bool
    var set: @MainActor (Bool) async -> Void

    var body: some View {
        KSettingToggle(String(localized: "Names from Contacts"),
                       detail: isOn
                           ? String(localized: "The names stay on this Mac, never in the space.")
                           : String(localized: "Instead of phone numbers. Knode asks for access first."),
                       isOn: Binding(get: { isOn }, set: { on in Task { await set(on) } }))
    }
}

/// Every chat, channel or folder, each with a switch: on is read, off is left out.
private struct ContainersStep: View {
    let flow: SourceConnectFlow
    @State private var filter = ""

    private var shown: [SourceContainer] {
        let words = filter.trimmingCharacters(in: .whitespaces)
        return words.isEmpty ? flow.containers : flow.containers.filter { $0.name.localizedStandardContains(words) }
    }

    var body: some View {
        let noun = flow.containerNoun
        VStack(alignment: .leading, spacing: KSpace.x3) {
            if flow.source.picks {
                Text("Which \(noun) should it read?").font(KFont.ui(14, .semibold))
                KExplanation(String(localized: "None is read until you pick it."))
            } else {
                Text("Switch off the \(noun) you want to leave out").font(KFont.ui(14, .semibold))
                KExplanation(String(localized: "Everything else comes in, also new ones."))
            }
            if flow.containers.count > 8 {
                KSearchField(placeholder: String(localized: "Find"), text: $filter, size: .small)
            }
            KCard(padding: KSpace.x2) {
                if !flow.containersLoaded, flow.isBusy {
                    HStack(spacing: KSpace.x2) { KSpinner(); KExplanation(String(localized: "Asking \(flow.source.name)")) }
                        .padding(KSpace.x2)
                } else if flow.containers.isEmpty {
                    KExplanation(flow.containersLoaded ? String(localized: "No \(noun) yet. New ones come in as they appear.") : String(localized: "Knode can list them once \(flow.source.name) can be read."))
                        .padding(KSpace.x2)
                } else {
                    KScrollView {
                        VStack(alignment: .leading, spacing: 0) {
                            ForEach(shown) { container in
                                Toggle(isOn: Binding(get: { !container.excluded }, set: { on in Task { await flow.setIncluded(on, container) } })) {
                                    Text(container.name).font(KFont.ui(13)).lineLimit(1)
                                }
                                .toggleStyle(KToggleStyle())
                                .disabled(flow.isBusy)
                                .padding(.horizontal, KSpace.x2)
                                .padding(.vertical, 6)
                            }
                        }
                    }
                    .frame(height: min(CGFloat(shown.count) * 36 + 8, 260))
                }
            }
            if !flow.isManaging {
                KPoints([.init(.pause, String(localized: "Nothing is read until you start it"))])
            } else {
                KExplanation(String(localized: "What already came in stays."))
            }
        }
    }
}

/// The account a connector reads, on this Mac: who it is signed in as, with Sign out, or Sign in.
private struct SourceAccountRow: View {
    @Environment(SourcesModel.self) private var sources
    @Environment(\.kOverlays) private var overlays
    let source: SourceStatus
    let account: SourceAccountState

    var body: some View {
        switch account {
        case .signedIn(let name):
            KSettingRow(String(localized: "Signed in"), detail: name.isEmpty ? String(localized: "The sign-in is kept in your Keychain.") : String(localized: "As \(name). The sign-in is kept in your Keychain.")) {
                KButton(String(localized: "Sign out"), icon: .key, kind: .ghost, size: .small) { confirmSignOut() }
                    .disabled(sources.isBusy)
            }
        default:
            KSettingRow(String(localized: "Not signed in"), detail: String(localized: "\(source.name) reads nothing until you sign in.")) {
                if source.isConnected, sources.signIns.flow(for: source) != nil {
                    KButton(String(localized: "Sign in"), icon: .connect, size: .small) {
                        overlays?.connectingSource = sources.connectFlow(for: source, signInAgain: true)
                    }
                    .disabled(sources.isBusy)
                }
            }
        }
    }

    private func confirmSignOut() {
        overlays?.confirmation = KConfirmation(
            title: String(localized: "Sign out of \(source.name)?"),
            message: String(localized: "It brings in nothing more, in any space, until you sign in again. What it brought in stays."),
            confirmTitle: String(localized: "Sign out"),
            isDestructive: true,
            confirmIcon: .key
        ) { [sources] in Task { await sources.signOut(source) } }
    }
}

#if DEBUG
/// A sources client for previews: answers at once, signs in after one step.
private struct PreviewSourcesClient: SourcesClient {
    var account: SourceAccountState

    func list(in space: URL) async throws -> [SourceStatus] { [] }
    func containers(of source: String, in space: URL) async throws -> [SourceContainer] {
        [SourceContainer(id: "c1", name: "general"), SourceContainer(id: "c2", name: "random", excluded: true)]
    }
    func connect(_ source: String, history: SourceHistory, on: Bool, in space: URL) async throws -> SourceStatus { SourcesPreviews.slack }
    func setOn(_ on: Bool, _ source: String, in space: URL) async throws -> SourceStatus { SourcesPreviews.slack }
    func exclude(_ container: SourceContainer, from source: String, in space: URL) async throws -> SourceStatus { SourcesPreviews.slack }
    func include(_ container: String, in source: String, in space: URL) async throws -> SourceStatus { SourcesPreviews.slack }
    func run(_ source: String, in space: URL) async throws -> SourceStatus { SourcesPreviews.slack }
    func setMedia(_ maxMB: Int64?, _ source: String, in space: URL) async throws -> SourceStatus { SourcesPreviews.slack }
    func disconnect(_ source: String, in space: URL) async throws {}
    func account(of source: String) async throws -> SourceAccountState { account }
    func signIn(_ source: String, _ step: SourceSignInRequest) async throws -> SourceAccountState {
        if case .browser = step { try await Task.sleep(for: .seconds(3600)) }
        return account
    }
    func signOut(_ source: String) async throws -> Bool { true }
    func setContactNames(_ names: [String: String]) async throws -> Int { names.count }
}

enum SourcesPreviews {
    static let slack = SourceStatus(id: "slack", name: "Slack", kind: "connector", reads: "The channels and messages you are in on Slack",
                                    permissions: [.signIn, .network], container: "channel", state: .off)

    @MainActor static func sheet(_ account: SourceAccountState) -> some View {
        let client = PreviewSourcesClient(account: account)
        let flow = SourceConnectFlow(source: slack, space: URL(filePath: "/tmp/Preview.knode"), client: client,
                                     signIn: ServiceSourceSignIn(client: client), openURL: { _ in }, onChange: { _ in })
        return ConnectSourceSheet(flow: flow) {}
            .padding(KSpace.x6)
            .frame(width: 560)
            .knodeTheme(background: true)
    }
}

#Preview("Slack, signed out: waiting for the browser") {
    SourcesPreviews.sheet(.openBrowser(url: URL(string: "https://slack.com/oauth/v2/authorize")!))
}

#Preview("Slack, signed in: history") {
    SourcesPreviews.sheet(.signedIn(account: "Ada at Example"))
}

#Preview("Telegram code") {
    let client = PreviewSourcesClient(account: .codeSent(via: "the Telegram app"))
    let telegram = SourceStatus(id: "telegram", name: "Telegram", kind: "connector", reads: "Your Telegram chats",
                                permissions: [.signIn, .network], container: "chat", state: .off)
    return ConnectSourceSheet(flow: SourceConnectFlow(source: telegram, space: URL(filePath: "/tmp/Preview.knode"), client: client,
                                                      signIn: ServiceSourceSignIn(client: client), openURL: { _ in }, onChange: { _ in })) {}
        .padding(KSpace.x6)
        .frame(width: 560)
        .knodeTheme(background: true)
}
#endif
