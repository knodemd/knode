import AppKit
import Observation
import SwiftUI

/// The keys of a shortcut, as they are kept and shown.
struct KeyCombo: Codable, Hashable, Sendable {
    /// The key alone, in lower case, such as `k`.
    var key: String
    var command = true
    var shift = false
    var option = false
    var control = false

    var modifiers: EventModifiers {
        var all: EventModifiers = []
        if command { all.insert(.command) }
        if shift { all.insert(.shift) }
        if option { all.insert(.option) }
        if control { all.insert(.control) }
        return all
    }

    var keyEquivalent: KeyEquivalent { KeyEquivalent(key.first ?? " ") }

    /// As macOS orders them: Control, Option, Shift, Command.
    var keys: [KKey] {
        var all: [KKey] = []
        if control { all.append(.control) }
        if option { all.append(.option) }
        if shift { all.append(.shift) }
        if command { all.append(.command) }
        return all + [.char(key)]
    }

    /// The combination a key press makes, or nil when it cannot be a shortcut: it needs Command or
    /// Control, and a letter, a number or a sign.
    init?(key: String?, flags: NSEvent.ModifierFlags) {
        guard flags.contains(.command) || flags.contains(.control), let character = key?.lowercased().first,
              character.isLetter || character.isNumber || character.isPunctuation || character.isSymbol else { return nil }
        // A sign comes with its Shift already in it, such as the + of a US keyboard.
        let shift = flags.contains(.shift) && (character.isLetter || character.isNumber)
        self.init(key: String(character), command: flags.contains(.command), shift: shift,
                  option: flags.contains(.option), control: flags.contains(.control))
    }

    init(key: String, command: Bool = true, shift: Bool = false, option: Bool = false, control: Bool = false) {
        self.key = key
        self.command = command
        self.shift = shift
        self.option = option
        self.control = control
    }
}

/// Every command of the app with keys of its own: the menus, the hints beside a command and
/// Settings > Shortcuts all read them from here.
enum KShortcut: String, CaseIterable, Identifiable {
    case palette, find, home, graph, sidebar
    case newNote, newCanvas, newSpace, openSpace
    case links, attachments, history, undoChange, redoChange, biggerText, smallerText
    case record, recordInPerson, pauseRecording

    var id: Self { self }

    enum Group: CaseIterable, Identifiable {
        case go, create, note, record
        var id: Self { self }

        var title: String {
            switch self {
            case .go: String(localized: "Find and move around")
            case .create: String(localized: "Create and open")
            case .note: String(localized: "The open note")
            case .record: String(localized: "Recordings")
            }
        }
    }

    var group: Group {
        switch self {
        case .palette, .find, .home, .graph, .sidebar: .go
        case .newNote, .newCanvas, .newSpace, .openSpace: .create
        case .links, .attachments, .history, .undoChange, .redoChange, .biggerText, .smallerText: .note
        case .record, .recordInPerson, .pauseRecording: .record
        }
    }

    var title: String {
        switch self {
        case .palette: String(localized: "Search everything")
        case .find: String(localized: "Search in the space")
        case .home: String(localized: "Go to the space's home")
        case .graph: String(localized: "Show or hide the graph")
        case .sidebar: String(localized: "Show or hide the sidebar")
        case .newNote: String(localized: "New note")
        case .newCanvas: String(localized: "New canvas")
        case .newSpace: String(localized: "New space")
        case .openSpace: String(localized: "Open space")
        case .links: String(localized: "Links")
        case .attachments: String(localized: "Attachments")
        case .history: String(localized: "History")
        case .undoChange: String(localized: "Undo the last change to the note")
        case .redoChange: String(localized: "Redo the last change to the note")
        case .biggerText: String(localized: "Bigger text")
        case .smallerText: String(localized: "Smaller text")
        case .record: String(localized: "Record a meeting, or stop")
        case .recordInPerson: String(localized: "Record in person")
        case .pauseRecording: String(localized: "Pause or resume recording")
        }
    }

    var standard: KeyCombo {
        switch self {
        case .palette: KeyCombo(key: "k")
        case .find: KeyCombo(key: "f")
        case .home: KeyCombo(key: "h", shift: true)
        case .graph: KeyCombo(key: "m", shift: true)
        case .sidebar: KeyCombo(key: "s", control: true)
        case .newNote: KeyCombo(key: "n")
        case .newCanvas: KeyCombo(key: "n", option: true)
        case .newSpace: KeyCombo(key: "n", shift: true)
        case .openSpace: KeyCombo(key: "o")
        case .links: KeyCombo(key: "l", shift: true)
        case .attachments: KeyCombo(key: "a", shift: true)
        case .history: KeyCombo(key: "y")
        case .undoChange: KeyCombo(key: "z", option: true)
        case .redoChange: KeyCombo(key: "z", shift: true, option: true)
        case .biggerText: KeyCombo(key: "+")
        case .smallerText: KeyCombo(key: "-")
        case .record: KeyCombo(key: "r", shift: true)
        case .recordInPerson: KeyCombo(key: "r", shift: true, option: true)
        case .pauseRecording: KeyCombo(key: "p", option: true)
        }
    }
}

/// The keys the person chose for the commands of the app. Only what differs from the standard keys
/// is kept, so a command whose standard keys change later follows them.
@MainActor @Observable
final class ShortcutStore {
    static let shared = ShortcutStore(defaults: ProcessInfo.processInfo.environment.keys.contains { $0.hasPrefix("XCTest") } ? nil : .standard)
    static let key = "KnodeShortcuts"

    private(set) var changed: [String: KeyCombo] = [:]
    @ObservationIgnored private let defaults: UserDefaults?

    init(defaults: UserDefaults?) {
        self.defaults = defaults
        changed = defaults?.data(forKey: Self.key).flatMap { try? JSONDecoder().decode([String: KeyCombo].self, from: $0) } ?? [:]
    }

    subscript(_ shortcut: KShortcut) -> KeyCombo { changed[shortcut.rawValue] ?? shortcut.standard }

    func isChanged(_ shortcut: KShortcut) -> Bool { changed[shortcut.rawValue] != nil }

    /// Why a command cannot take these keys, or nil when it can.
    enum Conflict: Equatable {
        case command(KShortcut)
        /// Command-1 to Command-9 open the spaces, and macOS or the text has the rest.
        case reserved
    }

    /// Keys of macOS, of the text and of the spaces, which no command may take.
    private static let reserved: Set<KeyCombo> = {
        var all = Set("cvxazqwmh,.123456789".map { KeyCombo(key: String($0)) })
        all.insert(KeyCombo(key: "z", shift: true))
        all.insert(KeyCombo(key: "h", option: true))
        return all
    }()

    func conflict(of combo: KeyCombo, for shortcut: KShortcut) -> Conflict? {
        if Self.reserved.contains(combo) { return .reserved }
        return KShortcut.allCases.first { $0 != shortcut && self[$0] == combo }.map(Conflict.command)
    }

    /// Gives a command new keys, unless something else has them.
    @discardableResult
    func set(_ combo: KeyCombo, for shortcut: KShortcut) -> Conflict? {
        if let conflict = conflict(of: combo, for: shortcut) { return conflict }
        changed[shortcut.rawValue] = combo == shortcut.standard ? nil : combo
        save()
        return nil
    }

    /// Back to the standard keys. Refused while another command has them.
    @discardableResult
    func reset(_ shortcut: KShortcut) -> Conflict? { set(shortcut.standard, for: shortcut) }

    func resetAll() {
        changed = [:]
        save()
    }

    private func save() {
        guard let defaults else { return }
        if changed.isEmpty { defaults.removeObject(forKey: Self.key) } else { defaults.set(try? JSONEncoder().encode(changed), forKey: Self.key) }
    }
}

extension View {
    /// The keys of a command, as the person has them.
    @MainActor func keyboardShortcut(_ shortcut: KShortcut) -> some View {
        let combo = ShortcutStore.shared[shortcut]
        return keyboardShortcut(combo.keyEquivalent, modifiers: combo.modifiers)
    }
}

extension KShortcut {
    /// The keys to show beside the command.
    @MainActor var keys: [KKey] { ShortcutStore.shared[self].keys }
}
