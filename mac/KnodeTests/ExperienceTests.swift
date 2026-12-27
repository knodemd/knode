import AppKit
import SwiftUI
import Testing
@testable import Knode

/// The colours: those of the website, and readable in every palette.
struct PaletteTests {
    /// WCAG relative luminance and contrast.
    private func contrast(_ a: UInt32, _ b: UInt32) -> Double {
        func light(_ hex: UInt32) -> Double {
            let parts = [hex >> 16, hex >> 8, hex].map { part -> Double in
                let c = Double(part & 0xFF) / 255
                return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4)
            }
            return 0.2126 * parts[0] + 0.7152 * parts[1] + 0.0722 * parts[2]
        }
        let (x, y) = (light(a), light(b))
        return (max(x, y) + 0.05) / (min(x, y) + 0.05)
    }

    @Test(arguments: KColors.allCases, [true, false])
    func everyTextCanBeRead(colors: KColors, dark: Bool) {
        let p = colors.palette(dark: dark)
        for ground in [p.bg, p.panel, p.field] {
            #expect(contrast(p.fg, ground) >= 7)
            for text in [p.muted, p.mark, p.danger] { #expect(contrast(text, ground) >= 4.5, "\(colors) dark \(dark): \(String(text, radix: 16)) on \(String(ground, radix: 16))") }
        }
        #expect(contrast(p.onAccent, p.accent) >= 4.5)
        // A ring or a marker has to be told from what is behind it.
        #expect(contrast(p.glow, p.panel) >= 2.4)
    }

    @Test func sizesOfTextStepThroughTheListAndStopAtItsEnds() {
        #expect(NoteText.step(from: 15, by: 1) == 16)
        #expect(NoteText.step(from: 16, by: 1) == 18)
        #expect(NoteText.step(from: 20, by: 1) == 20)
        #expect(NoteText.step(from: 13, by: -1) == 13)
    }
}

struct TextMatchTests {
    @Test func aTitleGoesBeforeWhatIsAroundIt() {
        #expect(TextMatch.score("new note", title: "New note", around: []) == 5)
        #expect(TextMatch.score("new", title: "New note", around: []) == 4)
        #expect(TextMatch.score("note", title: "New note", around: []) == 3)
        #expect(TextMatch.score("note new", title: "New note", around: []) == 2)
        #expect(TextMatch.score("dark", title: "Light or dark", around: []) == 3)
        #expect(TextMatch.score("theme", title: "Light or dark", around: ["theme mode"]) == 1)
        #expect(TextMatch.score("zebra", title: "Light or dark", around: ["theme mode"]) == 0)
        #expect(TextMatch.score("  ", title: "Light or dark", around: []) == 0)
    }

    @Test func accentsAndCaseDoNotMatter() {
        #expect(TextMatch.score("sincronizacion", title: "Sincronización", around: []) == 5)
        #expect(TextMatch.score("ESPACIO", title: "Un espacio", around: []) == 3)
    }
}

struct SettingsSearchTests {
    @Test func everySectionIsInOneGroupAndCanBeFound() {
        #expect(SettingsTab.Group.allCases.flatMap(\.tabs) == SettingsTab.allCases)
        for tab in SettingsTab.allCases {
            #expect(SettingsSearch.find(tab.title).contains { $0.tab == tab && $0.group == nil })
        }
        let ids = SettingsSearch.entries.map(\.id)
        #expect(Set(ids).count == ids.count)
    }

    @Test func findsASettingByAnotherWord() {
        #expect(SettingsSearch.find("whatsapp").first?.tab == .sources)
        #expect(SettingsSearch.find("claude").contains { $0.tab == .agents })
        #expect(SettingsSearch.find("").isEmpty)
        #expect(SettingsSearch.find("qwertyuiop").isEmpty)
    }
}

@MainActor
struct ShortcutTests {
    @Test func noTwoCommandsHaveTheSameKeys() {
        let all = KShortcut.allCases.map(\.standard)
        #expect(Set(all).count == all.count)
        let store = ShortcutStore(defaults: nil)
        for shortcut in KShortcut.allCases { #expect(store.conflict(of: shortcut.standard, for: shortcut) == nil) }
    }

    @Test func newKeysAreKeptAndGoBack() throws {
        let suite = "knode-shortcuts-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = ShortcutStore(defaults: defaults)
        let combo = KeyCombo(key: "j")
        #expect(store.set(combo, for: .palette) == nil)
        #expect(ShortcutStore(defaults: defaults)[.palette] == combo)
        // Another command may take the keys left free, and then the first cannot go back.
        #expect(store.set(KShortcut.palette.standard, for: .graph) == nil)
        #expect(store.reset(.palette) == .command(.graph))
        store.resetAll()
        #expect(store[.palette] == KShortcut.palette.standard && defaults.data(forKey: ShortcutStore.key) == nil)
    }

    @Test func keysThatAreTakenAreRefused() {
        let store = ShortcutStore(defaults: nil)
        #expect(store.set(KeyCombo(key: "n"), for: .palette) == .command(.newNote))
        #expect(store.set(KeyCombo(key: "c"), for: .palette) == .reserved)
        #expect(store.set(KeyCombo(key: "3"), for: .palette) == .reserved)
        #expect(store.changed.isEmpty)
    }

    /// The menu bar of the app the tests run in has each command with the keys kept here.
    @Test func theMenusHaveTheKeysOfEachCommand() throws {
        func items(_ menu: NSMenu) -> [NSMenuItem] { menu.items.flatMap { [$0] + ($0.submenu.map(items) ?? []) } }
        let menu = items(try #require(NSApp.mainMenu))
        // The search field of a space has its keys on the field itself.
        for shortcut in KShortcut.allCases where shortcut != .find {
            let combo = shortcut.standard
            let found = menu.contains { item in
                let flags = item.keyEquivalentModifierMask
                // AppKit writes Shift-K either as "K" or as "k" with Shift.
                let shift = flags.contains(.shift) || item.keyEquivalent != item.keyEquivalent.lowercased()
                return item.keyEquivalent.lowercased() == combo.key && flags.contains(.command) == combo.command && shift == combo.shift
                    && flags.contains(.option) == combo.option && flags.contains(.control) == combo.control
            }
            #expect(found, "\(shortcut.rawValue)")
        }
    }

    @Test func aShortcutNeedsCommandOrControl() {
        #expect(KeyCombo(key: "K", flags: [.command, .shift]) == KeyCombo(key: "k", shift: true))
        #expect(KeyCombo(key: "+", flags: [.command, .shift]) == KShortcut.biggerText.standard)
        #expect(KeyCombo(key: "k", flags: [.option]) == nil)
        #expect(KeyCombo(key: "\u{F700}", flags: [.command]) == nil)
        #expect(KeyCombo(key: nil, flags: [.command]) == nil)
    }
}

@MainActor
struct CommandPaletteTests {
    private func item(_ title: String, _ section: PaletteItem.Section, suggested: Bool = false) -> PaletteItem {
        PaletteItem(id: "\(section)/\(title)", section: section, title: title, glyph: .note, isSuggested: suggested) {}
    }

    private func palette(find: @escaping @MainActor (String) async -> [PaletteItem] = { _ in [] }) -> CommandPaletteModel {
        CommandPaletteModel(
            commands: [item("New note", .actions, suggested: true), item("Rename Work", .actions), item("Garden", .projects), item("Appearance", .settings)],
            recent: (1...8).map { item("Recent \($0)", .notes) }, delay: .zero, findNotes: find)
    }

    @Test func startsWithTheRecentNotesAndASuggestion() {
        let palette = palette()
        #expect(palette.items.map(\.title) == ["Recent 1", "Recent 2", "Recent 3", "Recent 4", "Recent 5", "New note"])
        #expect(palette.selected?.title == "Recent 1")
    }

    @Test func whatIsCalledAsTypedGoesFirst() async {
        let palette = palette { _ in [self.item("Notes on something new", .notes)] }
        palette.query = "new"
        await palette.settle()
        #expect(palette.items.map(\.title) == ["New note", "Notes on something new"])
        palette.query = "something"
        await palette.settle()
        #expect(palette.selected?.title == "Notes on something new")
    }

    @Test func aGreaterThanSignLeavesOnlyActions() async {
        var asked: [String] = []
        let palette = palette { asked.append($0); return [] }
        palette.query = ">"
        #expect(palette.items.map(\.title) == ["New note", "Rename Work"])
        palette.query = "> ren"
        await palette.settle()
        #expect(palette.items.map(\.title) == ["Rename Work"] && asked.isEmpty)
    }

    @Test func theKeysGoRoundTheList() {
        let palette = palette()
        palette.move(.previous)
        #expect(palette.selected?.title == "New note")
        palette.move(.next)
        #expect(palette.selected?.title == "Recent 1")
        palette.move(.next)
        #expect(palette.selected?.title == "Recent 2")
        palette.query = "gar"
        #expect(palette.selected?.title == "Garden")
    }

    @Test func findsNotesAndGoesToThem() async throws {
        let model = AppModel(store: PreviewSpaceStore(), searchDelay: .zero, saveDelay: .seconds(60))
        await model.openExampleSpace()
        let note = try #require(model.recentNotes.first)
        let found = await model.findEverywhere(note.title)
        #expect(found.contains { $0.hit.id == note.id && $0.space.id == model.selectedSpaceID })
        // The sidebar's own search is left alone.
        #expect(model.searchText.isEmpty && model.searchResults == nil)

        #expect(model.isHome)
        model.mode = .graph
        await model.goToNote(note.id)
        #expect(model.editor?.nodeID == note.id && model.mode == .notes && !model.isHome)
        await model.goHome()
        #expect(model.isHome)
    }

    @Test func theHomeStaysAsItIsWhileSearching() async throws {
        let model = AppModel(store: PreviewSpaceStore(), searchDelay: .zero, saveDelay: .seconds(60))
        await model.openExampleSpace()
        let recent = model.recentNotes
        #expect(!recent.isEmpty && model.hasLoadedNotes)
        #expect(model.recentGroups.flatMap(\.notes) == recent)
        model.searchText = "nothing has these words"
        while model.searchResults == nil { try await Task.sleep(for: .milliseconds(10)) }
        #expect(model.nodes.isEmpty && model.recentNotes == recent)
        await model.selectSpace(nil)
        #expect(model.recentNotes.isEmpty && !model.hasLoadedNotes)
    }

    @Test func returnWaitsForTheNotesOfWhatIsTyped() async {
        let palette = CommandPaletteModel(commands: [], recent: [], delay: .milliseconds(20)) { [self] in [item("About \($0)", .notes)] }
        palette.query = "one"
        await palette.settle()
        palette.query = "two"
        #expect(palette.selected?.title == "About one")
        #expect(await palette.choice()?.title == "About two")
    }

    @Test func neverOpensOverASheet() {
        let model = AppModel(store: PreviewSpaceStore())
        model.sheet = .newSpace
        model.togglePalette()
        #expect(!model.isShowingPalette)
        model.sheet = nil
        model.noteToDelete = NoteDeletion(id: "a", title: "A")
        model.togglePalette()
        #expect(!model.isShowingPalette)
        model.noteToDelete = nil
        model.togglePalette()
        #expect(model.isShowingPalette)
        model.togglePalette()
        #expect(!model.isShowingPalette)
    }
}

struct NoteDateGroupTests {
    @Test func notesAreGroupedByWhenTheyChanged() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try #require(TimeZone(identifier: "UTC"))
        let now = try #require(calendar.date(from: DateComponents(year: 2026, month: 12, day: 27, hour: 9)))
        func note(_ days: Int) throws -> NodeSummary {
            NodeSummary(id: "\(days)", title: "\(days)", excerpt: "", updatedAt: try #require(calendar.date(byAdding: .day, value: -days, to: now)))
        }
        let groups = NoteDateGroup.groups(of: try [-1, 0, 1, 2, 7, 8, 30, 60, 400].map(note), now: now, calendar: calendar)
        #expect(groups.map(\.notes.count) == [2, 1, 2, 2, 1, 1])
        #expect(groups.flatMap(\.notes).map(\.id) == ["-1", "0", "1", "2", "7", "8", "30", "60", "400"])
        #expect(NoteDateGroup.groups(of: []).isEmpty)
    }
}

/// The palette under real key events, in a window nobody sees.
@MainActor
struct CommandPaletteKeysTests {
    private final class Log {
        var ran: [String] = []
        var closed = 0
    }

    @Test func typingMovingAndReturnRunWhatIsChosen() async throws {
        let log = Log()
        func item(_ title: String) -> PaletteItem {
            PaletteItem(id: title, section: .actions, title: title, glyph: .note, isSuggested: true) { log.ran.append(title) }
        }
        let palette = CommandPaletteModel(commands: [item("New note"), item("New space"), item("Open space")], recent: [], delay: .zero) { _ in [] }
        let window = NSWindow(contentRect: NSRect(x: -4000, y: -4000, width: 700, height: 560), styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: CommandPalette(palette: palette) { log.closed += 1 }.knodeTheme())
        window.orderBack(nil)
        defer { window.close() }
        try await Task.sleep(for: .milliseconds(300))
        // SwiftUI gives focus only in the key window, which a test must not take: the field is
        // made the first responder by hand.
        func field(in view: NSView?) -> NSTextField? {
            guard let view else { return nil }
            return (view as? NSTextField) ?? view.subviews.lazy.compactMap(field).first
        }
        let input = try #require(field(in: window.contentView))
        if window.firstResponder === window { window.makeFirstResponder(input) }

        func press(_ characters: String, code: UInt16) async throws {
            for type in [NSEvent.EventType.keyDown, .keyUp] {
                let event = try #require(NSEvent.keyEvent(with: type, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                                          windowNumber: window.windowNumber, context: nil, characters: characters,
                                                          charactersIgnoringModifiers: characters, isARepeat: false, keyCode: code))
                window.sendEvent(event)
            }
            try await Task.sleep(for: .milliseconds(80))
        }
        try await press("n", code: 45)
        try await press("e", code: 14)
        try await press("w", code: 13)
        #expect(palette.query == "new")
        #expect(palette.items.map(\.title) == ["New note", "New space"])
        try await press("\u{F701}", code: 125)
        #expect(palette.selected?.title == "New space")
        try await press("\r", code: 36)
        #expect(log.ran == ["New space"] && log.closed == 1)
        try await press("\u{1B}", code: 53)
        #expect(log.closed == 2)
    }
}

@MainActor
struct SourceTextSizeTests {
    @Test func aNewSizeStylesTheTextAndKeepsTheCaret() throws {
        let standard = UserDefaults.standard, before = standard.object(forKey: NoteText.sizeKey)
        defer { standard.set(before, forKey: NoteText.sizeKey) }
        standard.set(15.0, forKey: NoteText.sizeKey)
        let store = PreviewSpaceStore()
        let node = Node(id: "n", title: "N", body: "# One\n\nTwo **three**", createdAt: .now, updatedAt: .now)
        let coordinator = MarkdownSourceEditor.Coordinator(editor: NoteEditorModel(node: node, spaceID: "s", store: store))
        let text = NSTextView()
        text.textStorage?.delegate = coordinator.highlighter
        text.string = node.body
        text.setSelectedRange(NSRange(location: 9, length: 2))
        coordinator.textView = text
        func size(at index: Int) -> CGFloat? { (text.textStorage?.attribute(.font, at: index, effectiveRange: nil) as? NSFont)?.pointSize }
        #expect(size(at: 9) == 13.5)
        standard.set(20.0, forKey: NoteText.sizeKey)
        coordinator.resize(to: 20)
        #expect(size(at: 9) == 18 && (size(at: 2) ?? 0) > 18)
        #expect(text.selectedRange() == NSRange(location: 9, length: 2) && text.string == node.body)
    }
}
