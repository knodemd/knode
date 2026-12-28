import AppKit
import SwiftUI

/// The quiet sign of a space that syncs, in the list: nothing while all is well.
struct SyncBadge: View {
    let sign: SyncSign
    var peopleWaiting = 0
    @Environment(\.kTheme) private var theme

    var body: some View {
        HStack(spacing: KSpace.x1) {
            if peopleWaiting > 0 {
                KIcon(.people, size: .xs, color: theme.mark)
                    .kTooltip(String(localized: "\(peopleWaiting) people wait to be let in"))
                    .accessibilityLabel(String(localized: "\(peopleWaiting) people wait to be let in"))
            }
            if let glyph {
                KIcon(glyph, size: .xs, color: sign.kind == .needsYou ? theme.danger : theme.muted)
                    .kTooltip(sign.title)
                    .accessibilityLabel(sign.title)
            }
        }
    }

    private var glyph: KGlyph? {
        switch sign.kind {
        case .upToDate: nil
        case .syncing: .refresh
        case .offline: .cloud
        case .needsYou: .warning
        case .over: .close
        }
    }
}

/// How a space is doing, as a chip.
struct SyncChip: View {
    let sign: SyncSign

    var body: some View {
        switch sign.kind {
        case .upToDate: KChip(sign.title, icon: .done, kind: .accent)
        case .syncing: KChip(sign.title, icon: .refresh)
        case .offline: KChip(sign.title, icon: .cloud)
        case .needsYou: KChip(sign.title, icon: .warning)
        case .over: KChip(sign.title, icon: .close)
        }
    }
}

/// A code two people compare, large enough to read aloud.
struct CompareCode: View {
    let code: String
    var size: CGFloat = 20
    @Environment(\.kTheme) private var theme

    var body: some View {
        Text(code)
            .font(KFont.mono(size, .medium))
            .foregroundStyle(theme.fg)
            .textSelection(.enabled)
            .accessibilityLabel(String(localized: "Code"))
            .accessibilityValue(code.map(String.init).joined(separator: " "))
    }
}

/// The 24 words, numbered, in columns.
struct PhraseGrid: View {
    let phrase: String
    @Environment(\.kTheme) private var theme

    var body: some View {
        let words = RecoveryPhrase.words(phrase)
        let rows = (words.count + 3) / 4
        HStack(alignment: .top, spacing: KSpace.x4) {
            ForEach(0..<4, id: \.self) { column in
                VStack(alignment: .leading, spacing: KSpace.x2) {
                    ForEach(Array(words.enumerated()).filter { $0.offset / max(rows, 1) == column }, id: \.offset) { index, word in
                        HStack(spacing: KSpace.x2) {
                            Text(String(index + 1)).font(KFont.mono(11)).foregroundStyle(theme.muted).frame(width: 18, alignment: .trailing)
                            Text(word).font(KFont.mono(13, .medium)).foregroundStyle(theme.fg)
                        }
                        .accessibilityElement(children: .combine)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(KSpace.x4)
        .background(RoundedRectangle(cornerRadius: KRadius.control, style: .continuous).fill(theme.bg))
        .overlay(RoundedRectangle(cornerRadius: KRadius.control, style: .continuous).strokeBorder(theme.line))
    }
}

/// Copies a text and says so. What is secret is kept out of the histories of clipboard apps.
struct CopyButton: View {
    var title = String(localized: "Copy")
    let text: String
    var isSecret = false
    var kind: KButtonKind = .secondary
    var size: KControlSize = .small
    @State private var copied = false

    var body: some View {
        KButton(copied ? String(localized: "Copied") : title, icon: copied ? .done : .copy, kind: kind, size: size) {
            let board = NSPasteboard.general
            board.clearContents()
            board.setString(text, forType: .string)
            if isSecret { board.setString("", forType: NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType")) }
            copied = true
        }
    }
}

/// A name above a field or a choice.
struct SyncField<Content: View>: View {
    let title: String
    var detail: String?
    @ViewBuilder var content: Content
    @Environment(\.kTheme) private var theme

    init(_ title: String, detail: String? = nil, @ViewBuilder content: () -> Content) {
        self.title = title
        self.detail = detail
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            Text(title).kLineStyle(10.5).foregroundStyle(theme.muted)
            content
            if let detail { KExplanation(detail) }
        }
    }
}

/// A sheet that sync or the people of a space ask for.
enum SyncSheet: Identifiable {
    /// iCloud, for the first time or for one more space.
    case cloud(URL?)
    /// A server: for a space to share, or to join with a phrase.
    case server(space: URL?, hasPhrase: Bool)
    case folder(URL, hasPhrase: Bool)
    /// The phrase again, or one made now.
    case phrase
    /// Before the last place is removed, or everything stops: the phrase goes with it.
    case stopAll
    case invite(TeamModel)
    case open(OpenInviteModel)
    case compare(TeamModel, TeamPerson, Purpose)
    case deleteSpace(URL, name: String)
    case share(Node.ID, title: String, space: URL)
    case shareSpace(URL, name: String, projects: [ProjectSummary])
    case connectDevice(ConnectDeviceModel)
    case joinDevice(JoinDeviceModel)

    /// Why the code of a person is compared.
    enum Purpose: Hashable {
        case letIn, admin, passOn
    }

    var id: String {
        switch self {
        case .cloud(let url): "cloud \(url?.path ?? "")"
        case .server: "server"
        case .folder: "folder"
        case .phrase: "phrase"
        case .stopAll: "stop"
        case .invite: "invite"
        case .open: "open"
        case .compare(_, let person, _): "compare \(person.account)"
        case .deleteSpace: "delete"
        case .share(let node, _, _): "share \(node)"
        case .shareSpace: "share space"
        case .connectDevice: "connect device"
        case .joinDevice: "join device"
        }
    }
}

/// A sheet with the model it works on.
struct SyncSheetRequest: Identifiable {
    var sheet: SyncSheet
    var sync: SyncModel
    var id: String { sheet.id }
}

extension KOverlays {
    func show(_ sheet: SyncSheet, of sync: SyncModel) {
        sync.errorMessage = nil
        syncSheet = SyncSheetRequest(sheet: sheet, sync: sync)
    }
}
