import Foundation
import Observation

/// One line of the command palette: something to do, or somewhere to go.
struct PaletteItem: Identifiable {
    enum Section: Int, CaseIterable {
        case notes, actions, projects, spaces, settings

        var title: String {
            switch self {
            case .notes: String(localized: "Notes")
            case .actions: String(localized: "Actions")
            case .projects: String(localized: "Projects")
            case .spaces: String(localized: "Spaces")
            case .settings: String(localized: "Settings")
            }
        }
    }

    var id: String
    var section: Section
    var title: String
    var detail: String?
    var glyph: KGlyph
    /// The icon of a space, in place of the glyph.
    var emoji: String?
    var keys: [KKey] = []
    /// Words to find it by that are not on screen.
    var words = ""
    /// Shown before anything is typed.
    var isSuggested = false
    var run: @MainActor () -> Void
}

/// What the command palette lists for what is typed, apart from its view so it can be tested.
@MainActor @Observable
final class CommandPaletteModel {
    struct Group: Identifiable {
        var section: PaletteItem.Section
        var items: [PaletteItem]
        var id: PaletteItem.Section { section }
    }

    var query = "" {
        didSet {
            guard query != oldValue else { return }
            cursor = nil
            search()
        }
    }
    /// The line the keyboard is on; nil means the first.
    var cursor: PaletteItem.ID?
    private(set) var isSearching = false

    /// Everything that can be found without asking the space: actions, projects, spaces, settings.
    @ObservationIgnored private let commands: [PaletteItem]
    /// The notes last changed, for before anything is typed.
    @ObservationIgnored private let recent: [PaletteItem]
    @ObservationIgnored private let findNotes: @MainActor (String) async -> [PaletteItem]
    @ObservationIgnored private let delay: Duration
    @ObservationIgnored private var pending: Task<Void, Never>?
    private var found: [PaletteItem] = []

    init(commands: [PaletteItem], recent: [PaletteItem], delay: Duration = .milliseconds(120), findNotes: @escaping @MainActor (String) async -> [PaletteItem]) {
        self.commands = commands
        self.recent = recent
        self.delay = delay
        self.findNotes = findNotes
    }

    /// A `>` first leaves only what can be done, as in the editors people know.
    var onlyActions: Bool { query.hasPrefix(">") }
    private var words: String { (onlyActions ? String(query.dropFirst()) : query).trimmingCharacters(in: .whitespaces) }

    var groups: [Group] {
        let words = words
        if words.isEmpty {
            let shown = onlyActions ? commands.filter { $0.section == .actions } : Array(recent.prefix(5)) + commands.filter(\.isSuggested)
            return grouped(shown, limit: .max)
        }
        let commands = onlyActions ? commands.filter { $0.section == .actions } : commands
        let matches = TextMatch.rank(words, in: commands, title: \.title) { [$0.section.title, $0.detail ?? "", $0.words] }
        var groups = grouped((onlyActions ? [] : found) + matches, limit: 6)
        // What is called as typed goes first, whatever it is: "new note" is the action, not the
        // notes about new things.
        if let best = matches.first, TextMatch.score(words, title: best.title, around: []) >= 4,
           let index = groups.firstIndex(where: { $0.section == best.section }) {
            groups.insert(groups.remove(at: index), at: 0)
        }
        return groups
    }

    var items: [PaletteItem] { groups.flatMap(\.items) }

    var selected: PaletteItem? {
        let items = items
        return items.first { $0.id == cursor } ?? items.first
    }

    /// What Return runs. While a search is under way the notes listed are those of the words before,
    /// so it waits for the new ones, unless what is chosen is not a note.
    func choice() async -> PaletteItem? {
        if isSearching, selected?.section == .notes { await settle() }
        return isSearching ? nil : selected
    }

    func move(_ move: KListMove) {
        let ids = items.map(\.id)
        guard !ids.isEmpty else { return }
        // Past an end it comes round to the other, as in any palette.
        let current = selected?.id
        if move == .next, current == ids.last { cursor = ids.first } else
        if move == .previous, current == ids.first { cursor = ids.last } else {
            cursor = KListNavigation.target(after: move, from: current, in: ids)
        }
    }

    private func grouped(_ items: [PaletteItem], limit: Int) -> [Group] {
        PaletteItem.Section.allCases.compactMap { section in
            // The notes come with their own limit for each space.
            let own = items.filter { $0.section == section }.prefix(section == .notes ? .max : limit)
            return own.isEmpty ? nil : Group(section: section, items: Array(own))
        }
    }

    private func search() {
        pending?.cancel()
        let words = words
        guard !words.isEmpty, !onlyActions else {
            found = []
            isSearching = false
            return
        }
        isSearching = true
        pending = Task { [weak self, delay, findNotes] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled else { return }
            let notes = await findNotes(words)
            // What was typed since has its own search. The notes of before stay until then, so
            // the list does not flicker with every key.
            guard !Task.isCancelled, let self, self.words == words else { return }
            self.found = notes
            self.isSearching = false
        }
    }

    /// Waits for the search under way.
    func settle() async { await pending?.value }
}

/// A note the palette found, with the space it is in.
struct FoundNote: Hashable {
    var hit: SearchHit
    var space: Space
}
