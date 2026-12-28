import SwiftUI

/// One thing to find in the settings: what it is called on screen, the section of the window it
/// is in, and other words people use for it.
struct SettingsEntry: Identifiable, Hashable {
    var title: String
    var tab: SettingsTab
    /// The title of the group it is in, to scroll to. Nil shows the section from its top.
    var group: String?
    /// Words that are not on screen, in the language of the app.
    var words = ""

    var id: String { "\(tab.rawValue)/\(group ?? "")/\(title)" }
}

/// Finding a setting by what it is called, where it is or what people call it.
enum SettingsSearch {
    static var entries: [SettingsEntry] {
        var all: [SettingsEntry] = []
        func entry(_ title: String, _ tab: SettingsTab, _ group: String? = nil, _ words: String = "") {
            all.append(SettingsEntry(title: title, tab: tab, group: group, words: words))
        }
        let service = String(localized: "Knode Service")
        let look = String(localized: "Colors")
        let notes = String(localized: "Notes")
        for tab in SettingsTab.allCases { entry(tab.title, tab, nil, tab.subtitle) }
        entry(service, .general, service, String(localized: "background process daemon stop start"))
        entry(String(localized: "Start at login"), .general, service, String(localized: "launch open automatically boot"))
        entry(String(localized: "Space for agents"), .general, String(localized: "Agents and capture"), String(localized: "default space memory write"))
        entry(String(localized: "The knode command"), .general, String(localized: "Command line tool"), String(localized: "terminal cli install uninstall"))
        entry(String(localized: "Light or dark"), .appearance, look, String(localized: "theme mode night appearance"))
        entry(String(localized: "Palette"), .appearance, look, String(localized: "theme violet ink paper black white"))
        entry(String(localized: "Open notes in"), .appearance, notes, String(localized: "source split preview markdown reading layout"))
        entry(String(localized: "Text size"), .appearance, notes, String(localized: "font bigger smaller zoom"))
        entry(String(localized: "Text width"), .appearance, notes, String(localized: "column line length"))
        entry(String(localized: "Keyboard shortcuts"), .shortcuts, nil, String(localized: "keys hotkeys keybindings"))
        for shortcut in KShortcut.allCases { entry(shortcut.title, .shortcuts, shortcut.group.title, String(localized: "shortcut keys")) }
        entry(String(localized: "Capture agent conversations into this space"), .spaces, String(localized: "Capture"), String(localized: "save chats automatically privacy"))
        entry(String(localized: "Folders"), .spaces, String(localized: "Folders"), String(localized: "project files watch"))
        entry(String(localized: "Connectors"), .sources, String(localized: "Connectors"), "mail gmail whatsapp telegram slack granola calendar photos imessage notes")
        entry(String(localized: "Transcription models"), .recordings, String(localized: "Better transcripts"), "whisper voices speakers download")
        entry(String(localized: "Your words"), .recordings, String(localized: "Your words"), String(localized: "dictionary names vocabulary"))
        entry(String(localized: "Search by meaning"), .search, SettingsTab.search.title, String(localized: "semantic model download embeddings"))
        entry(String(localized: "Connect an agent"), .agents, String(localized: "Agents and access"), "claude codex cursor gemini copilot mcp")
        entry(String(localized: "Connect claude.ai or ChatGPT"), .remote, String(localized: "Remote access"), String(localized: "phone mobile web tailscale"))
        let advanced = String(localized: "Folders and servers")
        entry(String(localized: "Connect a device"), .devices, String(localized: "Connect a device"), String(localized: "iphone ipad phone tablet computer android qr code scan pair sync"))
        entry(String(localized: "This Mac joins another"), .devices, String(localized: "Connect a device"), String(localized: "paste code pair sync"))
        entry(String(localized: "Your devices"), .devices, String(localized: "Your devices"), String(localized: "remove rename sign out lost stolen"))
        entry(String(localized: "Your spaces"), .devices, String(localized: "Your spaces"), String(localized: "sync turn on off which"))
        entry(String(localized: "Recovery phrase"), .devices, advanced, String(localized: "24 words backup key"))
        entry("iCloud", .devices, advanced, String(localized: "sync apple"))
        entry(String(localized: "A folder"), .devices, advanced, String(localized: "sync disk nas"))
        entry(String(localized: "A Knode server"), .devices, advanced, "knode cloud sync")
        entry(String(localized: "Stop everything"), .devices, advanced, String(localized: "sync turn off forget"))
        entry(String(localized: "Invitations"), .sharing, String(localized: "Invitations"), String(localized: "open link join shared space"))
        entry(String(localized: "People"), .sharing, String(localized: "Shared spaces"), String(localized: "invite share team roles"))
        entry(String(localized: "Your name"), .sharing, String(localized: "You"), String(localized: "profile account"))
        entry(String(localized: "Your code"), .sharing, String(localized: "You"), String(localized: "compare verify"))
        entry(String(localized: "Links anyone can open"), .sharing, String(localized: "Links anyone can open"), String(localized: "share public"))
        entry(String(localized: "Version"), .about, nil, String(localized: "update release"))
        entry(String(localized: "Report a problem"), .about, String(localized: "Help"), "github issue bug")
        return all
    }

    /// The settings `query` finds, best first: every word has to be somewhere in the entry, and a
    /// match in its title goes before one in the words around it.
    static func find(_ query: String, in entries: [SettingsEntry] = entries) -> [SettingsEntry] {
        TextMatch.rank(query, in: entries, title: \.title) { [$0.tab.title, $0.group ?? "", $0.words] }
    }
}

/// Matching what is typed against names, with no regard for case or accents. Settings and the
/// command palette rank the same way.
enum TextMatch {
    static func plain(_ text: String) -> String {
        text.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current)
    }

    /// 5 the whole title, 4 its start, 3 the start of a word of it, 2 somewhere in it, 1 only in
    /// the words around it, 0 not found.
    static func score(_ query: String, title: String, around: [String]) -> Int {
        let query = plain(query).trimmingCharacters(in: .whitespaces), title = plain(title)
        guard !query.isEmpty else { return 0 }
        if title == query { return 5 }
        if title.hasPrefix(query) { return 4 }
        if title.contains(" \(query)") { return 3 }
        let words = query.split(separator: " ")
        if words.allSatisfy({ title.contains($0) }) { return 2 }
        let all = ([title] + around.map(plain)).joined(separator: " ")
        return words.allSatisfy { all.contains($0) } ? 1 : 0
    }

    static func rank<Item>(_ query: String, in items: [Item], title: (Item) -> String, around: (Item) -> [String]) -> [Item] {
        var found: [(item: Item, index: Int, score: Int)] = []
        for (index, item) in items.enumerated() {
            let score = score(query, title: title(item), around: around(item))
            if score > 0 { found.append((item, index, score)) }
        }
        found.sort { $0.score == $1.score ? $0.index < $1.index : $0.score > $1.score }
        return found.map(\.item)
    }
}

/// The setting the window was asked to show: its group scrolls into view and lights up for a moment.
@MainActor @Observable
final class SettingsTarget {
    static let shared = SettingsTarget()
    private(set) var group: String?
    private(set) var row: String?
    /// Another number each time there is somewhere to scroll to: a setting was asked for, also the
    /// same one again, or its group came on screen after that.
    private(set) var moves = 0
    @ObservationIgnored private var ending: Task<Void, Never>?

    func show(_ entry: SettingsEntry) {
        group = entry.group
        row = entry.group == nil ? nil : entry.title
        moves += 1
        ending?.cancel()
        ending = Task { [weak self] in
            try? await Task.sleep(for: .seconds(2.2))
            guard !Task.isCancelled else { return }
            self?.row = nil
            self?.group = nil
        }
    }

    /// Some groups come on screen once their space has loaded.
    func appeared(_ group: String) {
        if group == self.group { moves += 1 }
    }
}

extension View {
    /// Lights the row up while the settings point at it.
    func settingsTarget(_ title: String) -> some View { modifier(SettingsTargetGlow(title: title)) }
}

private struct SettingsTargetGlow: ViewModifier {
    let title: String
    @Environment(\.kTheme) private var theme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        let lit = SettingsTarget.shared.row == title
        content
            .background {
                RoundedRectangle(cornerRadius: KRadius.row, style: .continuous)
                    .fill(theme.highlight)
                    .padding(-KSpace.x2)
                    .opacity(lit ? 1 : 0)
            }
            .animation(KMotion.animation(0.3, reduceMotion: reduceMotion), value: lit)
    }
}
