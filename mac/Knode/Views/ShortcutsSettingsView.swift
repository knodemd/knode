import AppKit
import SwiftUI

/// Settings > Shortcuts: every command with keys of its own, to see and to change.
struct ShortcutsSettingsView: View {
    var store = ShortcutStore.shared
    @State private var recording: KShortcut?
    /// What was wrong with the last keys tried, and for which command.
    @State private var problem: (shortcut: KShortcut, message: String)?

    var body: some View {
        KSettingsPane {
            ForEach(KShortcut.Group.allCases) { group in
                KSettingsSection(group.title) {
                    if group == .go, !store.changed.isEmpty {
                        KButton(String(localized: "Reset all"), icon: .undo, kind: .ghost, size: .small) {
                            store.resetAll()
                            problem = nil
                        }
                    }
                } content: {
                    let shortcuts = KShortcut.allCases.filter { $0.group == group }
                    ForEach(shortcuts) { shortcut in
                        if shortcut != shortcuts.first { KHairline() }
                        row(shortcut)
                    }
                    if group == .go {
                        KHairline()
                        KSettingRow(String(localized: "Open one of the first nine spaces"), detail: String(localized: "In the order of the sidebar.")) {
                            HStack(spacing: 6) {
                                KKeyHint([.command, .char("1")])
                                Text(verbatim: "–")
                                KKeyHint([.command, .char("9")])
                            }
                            .padding(.trailing, KSpace.x2)
                        }
                    }
                }
            }
        }
        .onDisappear { recording = nil }
    }

    private func row(_ shortcut: KShortcut) -> some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            KSettingRow(shortcut.title) {
                KSettingReset(isChanged: store.isChanged(shortcut)) { tell(store.reset(shortcut), shortcut) }
                ShortcutRecorder(combo: store[shortcut], isRecording: Binding(get: { recording == shortcut }, set: { on in
                    recording = on ? shortcut : nil
                    if on { problem = nil }
                })) { combo in tell(store.set(combo, for: shortcut), shortcut) }
                    .accessibilityLabel(shortcut.title)
            }
            if let problem, problem.shortcut == shortcut { KErrorText(problem.message) }
        }
    }

    private func tell(_ conflict: ShortcutStore.Conflict?, _ shortcut: KShortcut) {
        switch conflict {
        case nil: problem = nil
        case .command(let other)?: problem = (shortcut, String(localized: "“\(other.title)” has those keys. Change them there first."))
        case .reserved?: problem = (shortcut, String(localized: "Those keys are taken by macOS, the text or the spaces."))
        }
    }
}

/// The keys of a command as a button: a click listens for the next ones.
private struct ShortcutRecorder: View {
    var combo: KeyCombo
    @Binding var isRecording: Bool
    var record: (KeyCombo) -> Void
    @Environment(\.kTheme) private var theme
    @State private var hovering = false
    @State private var monitor: Any?

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: KRadius.small, style: .continuous)
        Button { isRecording = true } label: {
            Group {
                if isRecording {
                    Text("Press the new keys").font(KFont.ui(12, .medium)).foregroundStyle(theme.mark)
                } else {
                    KKeyHint(combo.keys)
                }
            }
            .padding(.horizontal, KSpace.x2)
            .frame(minWidth: 72, minHeight: 26, alignment: isRecording ? .center : .trailing)
            .background(shape.fill(isRecording ? theme.highlight : hovering ? theme.hoverFill : .clear))
            .overlay(shape.strokeBorder(isRecording ? theme.indigo : hovering ? theme.line : .clear))
            .contentShape(shape)
        }
        .buttonStyle(KPlainButtonStyle())
        .onHover { hovering = $0 }
        .kTooltip(isRecording ? nil : String(localized: "Change"))
        .accessibilityValue(isRecording ? String(localized: "Press the new keys") : combo.keys.map(\.title).joined(separator: " "))
        .onChange(of: isRecording) { _, on in on ? listen() : stop() }
        .onDisappear(perform: stop)
    }

    private func listen() {
        stop()
        monitor = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .leftMouseDown]) { event in
            // A click elsewhere, or Escape, leaves the keys as they were.
            guard event.type == .keyDown else {
                isRecording = false
                // On the button itself the click ends here, or letting go would start again.
                return hovering ? nil : event
            }
            if event.keyCode != 53 {
                guard let combo = KeyCombo(key: event.charactersIgnoringModifiers, flags: event.modifierFlags) else {
                    NSSound.beep()
                    return nil
                }
                record(combo)
            }
            isRecording = false
            return nil
        }
    }

    private func stop() {
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
    }
}
