import SwiftUI

// The building blocks of the settings window, the menu bar panel and the sheets of this part of
// the app, made of the design system's components.

/// A settings pane: scrolls on the background, sections stacked with room between them.
struct KSettingsPane<Content: View>: View {
    @ViewBuilder var content: Content

    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        ScrollViewReader { proxy in
            KScrollView {
                VStack(alignment: .leading, spacing: KSpace.x6) { content }
                    .padding(.horizontal, KSpace.x8)
                    .padding(.vertical, KSpace.x6)
                    // Wider, the switches would be too far from what they switch.
                    .frame(maxWidth: 780, alignment: .leading)
                    .frame(maxWidth: .infinity)
            }
            .task(id: SettingsTarget.shared.moves) {
                guard let group = SettingsTarget.shared.group else { return }
                // The pane may have just come on screen: its groups are laid out a moment later.
                try? await Task.sleep(for: .milliseconds(60))
                withAnimation(KMotion.animation(reduceMotion: reduceMotion)) { proxy.scrollTo(SettingsGroupID(title: group), anchor: .top) }
            }
        }
    }
}

/// What a group of settings is scrolled to by.
struct SettingsGroupID: Hashable {
    var title: String
}

/// A group of settings: a Knode Line label above a card.
struct KSettingsSection<Content: View, Accessory: View>: View {
    var title: String
    var highlighted = false
    @ViewBuilder var accessory: Accessory
    @ViewBuilder var content: Content

    init(_ title: String, highlighted: Bool = false, @ViewBuilder accessory: () -> Accessory = { EmptyView() },
         @ViewBuilder content: () -> Content) {
        self.title = title
        self.highlighted = highlighted
        self.accessory = accessory()
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            KSectionLabel(title) { accessory }
                .padding(.horizontal, KSpace.x1)
            KCard(highlighted: highlighted, padding: KSpace.x4) {
                VStack(alignment: .leading, spacing: KSpace.x3) { content }
            }
        }
        .id(SettingsGroupID(title: title))
        .onAppear { SettingsTarget.shared.appeared(title) }
    }
}

/// One setting: a title and a line of explanation, with its control at the trailing edge.
struct KSettingRow<Trailing: View>: View {
    var title: String
    var detail: String?
    var icon: String?
    /// The tile before the title: what the setting is about, at a glance.
    var symbol: KSymbol?
    @ViewBuilder var trailing: Trailing
    @Environment(\.kTheme) private var theme

    init(_ title: String, detail: String? = nil, icon: String? = nil, symbol: KSymbol? = nil, @ViewBuilder trailing: () -> Trailing) {
        self.title = title
        self.detail = detail
        self.icon = icon
        self.symbol = symbol
        self.trailing = trailing()
    }

    var body: some View {
        HStack(alignment: .center, spacing: KSpace.x3) {
            if let symbol { KTile(symbol, size: 30) }
            KSettingText(title: title, detail: detail, icon: icon)
            Spacer(minLength: KSpace.x3)
            trailing
        }
        .settingsTarget(title)
    }
}

/// The title and explanation of a setting.
struct KSettingText: View {
    var title: String
    var detail: String?
    var icon: String?
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 6) {
                if let icon { Text(icon) }
                Text(title).font(KFont.ui(13, .medium)).foregroundStyle(theme.fg)
            }
            if let detail {
                Text(detail).font(KFont.ui(12)).foregroundStyle(theme.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// A switch with a title and a line of explanation, the whole row its label.
struct KSettingToggle: View {
    var title: String
    var detail: String?
    var symbol: KSymbol?
    @Binding var isOn: Bool

    init(_ title: String, detail: String? = nil, symbol: KSymbol? = nil, isOn: Binding<Bool>) {
        self.title = title
        self.detail = detail
        self.symbol = symbol
        self._isOn = isOn
    }

    var body: some View {
        Toggle(isOn: $isOn) {
            HStack(spacing: KSpace.x3) {
                if let symbol { KTile(symbol, size: 30) }
                KSettingText(title: title, detail: detail)
            }
        }
            .toggleStyle(KToggleStyle())
            .settingsTarget(title)
    }
}

/// A one-pixel line between the rows of a card.
struct KHairline: View {
    @Environment(\.kTheme) private var theme

    var body: some View { Rectangle().fill(theme.line).frame(height: 1) }
}

/// A paragraph of explanation in the muted colour.
struct KExplanation: View {
    var text: String
    var size: CGFloat = 12
    @Environment(\.kTheme) private var theme

    init(_ text: String, size: CGFloat = 12) {
        self.text = text
        self.size = size
    }

    var body: some View {
        Text(text).font(KFont.ui(size)).foregroundStyle(theme.muted)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// What went wrong, in the danger colour.
/// Something worth fixing that does not stop anything, tinted as a warning banner.
struct KWarningText: View {
    var message: String
    @Environment(\.kTheme) private var theme

    init(_ message: String) { self.message = message }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: KSpace.x2) {
            KIcon(.warning, size: .sm, color: theme.mark).alignmentGuide(.firstTextBaseline) { $0[.bottom] - 2 }
            Text(message).font(KFont.ui(12)).foregroundStyle(theme.fg)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

struct KErrorText: View {
    var message: String
    @Environment(\.kTheme) private var theme

    init(_ message: String) { self.message = message }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: KSpace.x2) {
            KIcon(.warning, size: .sm, color: theme.danger).alignmentGuide(.firstTextBaseline) { $0[.bottom] - 2 }
            Text(message).font(KFont.ui(12)).foregroundStyle(theme.danger)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// The top of a sheet: a kicker, its title and message, and a close button.
struct KSheetTitle: View {
    var kicker: String?
    var title: String
    var message: String?
    var close: () -> Void

    var body: some View {
        HStack(alignment: .top, spacing: KSpace.x3) {
            KSheetHeader(kicker: kicker, title: title, message: message)
            KIconButton(.close, title: String(localized: "Close"), size: .small, action: close)
                .keyboardShortcut(.cancelAction)
        }
    }
}

/// A sheet's own surface, for sheets that the window may present as a system sheet: the panel
/// colour edge to edge, with the sheet's padding. Inside our own sheet, whose card already has
/// both, it only lays out the content.
struct KSheetSurface<Content: View>: View {
    var width: CGFloat
    @ViewBuilder var content: Content
    @Environment(\.kTheme) private var theme
    @Environment(\.kInSheetCard) private var inSheetCard

    var body: some View {
        let stack = VStack(alignment: .leading, spacing: KSpace.x5) { content }
        if inSheetCard {
            stack.frame(width: width, alignment: .topLeading)
        } else {
            stack
                .padding(KSpace.x6)
                .frame(width: width, alignment: .topLeading)
                .background(theme.panel)
        }
    }
}

/// The part of a sheet between its title and its buttons: as tall as its content, and scrolling
/// when the window is shorter than the sheet would be.
struct KSheetScroll<Content: View>: View {
    @ViewBuilder var content: Content
    @State private var height: CGFloat = 0

    var body: some View {
        KScrollView(outset: KSpace.x3) {
            content
                .frame(maxWidth: .infinity, alignment: .leading)
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(maxHeight: height)
    }
}

/// The confirmations and sheets of a window of this part of the app, shown over the whole window
/// rather than over the pane that asks for them.
@MainActor @Observable
final class KOverlays {
    var confirmation: KConfirmation?
    var connecting: ConnectableAgent?
    var connectingSource: SourceConnectFlow?
    /// What to show once the Connect sheet of a source closes, such as Connect your things again.
    var afterConnectingSource: (@MainActor () -> Void)?
    /// The other ways to read Gmail, when this build cannot sign in with Google.
    var gmailWays: ConnectSources.GmailWays?
    var addingProject: PendingProject?
    var keepingMedia: SpaceMediaModel?
    var syncSheet: SyncSheetRequest?
    /// The space whose Recently Deleted is shown.
    var recentlyDeleted: URL?

    /// Whether any of them shows.
    var isPresenting: Bool {
        confirmation != nil || connecting != nil || connectingSource != nil || gmailWays != nil || addingProject != nil || keepingMedia != nil
            || syncSheet != nil || recentlyDeleted != nil
    }
}

extension EnvironmentValues {
    @Entry var kOverlays: KOverlays?
    /// Whether the view is inside our own sheet's card, which draws the surface and padding.
    @Entry var kInSheetCard = false
}

extension View {
    /// Shows the confirmations and the connect sheet asked for inside this view, over it.
    func kOverlayHost(_ overlays: KOverlays) -> some View {
        @Bindable var overlays = overlays
        return self
            .environment(\.kOverlays, overlays)
            .kSheet(item: $overlays.connecting, width: 520) { agent in
                ConnectAgentView(initial: agent) { overlays.connecting = nil }
            }
            .kSheet(item: $overlays.connectingSource, width: 560) { flow in
                ConnectSourceSheet(flow: flow) { overlays.connectingSource = nil }
            }
            .onChange(of: overlays.connectingSource == nil) { _, closed in
                // However it closed: Done, Cancel or Escape.
                guard closed, let after = overlays.afterConnectingSource else { return }
                overlays.afterConnectingSource = nil
                after()
            }
            .kSheet(item: $overlays.gmailWays, width: 560) { ways in GmailWaysSheet(ways: ways, overlays: overlays) }
            .kSheet(item: $overlays.addingProject, width: 540) { project in
                AddProjectSheet(project: project) { overlays.addingProject = nil }
            }
            .kSheet(item: $overlays.keepingMedia, width: 600) { model in
                SpaceMediaSheet(model: model, close: { overlays.keepingMedia = nil }, confirm: { overlays.confirmation = $0 })
            }
            .kSheet(item: $overlays.syncSheet, width: 540) { request in
                SyncSheetView(request: request) { overlays.syncSheet = nil }.id(request.id)
            }
            .kSheet(item: $overlays.recentlyDeleted, width: nil) { url in
                RecentlyDeletedSheet(url: url) { overlays.recentlyDeleted = nil }
            }
            .kConfirm($overlays.confirmation)
            .kPromptHost()
    }
}
