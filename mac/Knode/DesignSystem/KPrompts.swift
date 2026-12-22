import AppKit
import Observation
import SwiftUI

/// A question or a message from a part of the app with no view of its own, such as the command
/// line tool installer.
struct KPrompt: Identifiable, Equatable {
    let id = UUID()
    var title: String
    var message: String
    /// The button that goes ahead, or that closes a message.
    var confirm: String
    /// The button that does not, or nil for a message that is only read.
    var cancel: String?
}

/// Shows prompts, one at a time, as a Knode sheet over the window in front.
@MainActor
@Observable
final class KPrompts {
    static let shared = KPrompts()

    private(set) var current: KPrompt?
    /// The window that shows it: the one in front when it was asked.
    private(set) var host: UUID?

    /// Opens a window to show a prompt in when the app has none.
    @ObservationIgnored var openWindow: (@MainActor () -> Void)?

    @ObservationIgnored private var waiting: [(KPrompt, CheckedContinuation<Bool, Never>)] = []
    @ObservationIgnored private var answer: CheckedContinuation<Bool, Never>?
    /// The open windows that can show prompts, the one in front last.
    @ObservationIgnored private var hosts: [UUID] = []

    /// Asks and waits. True when the person chose `confirm`; closing the sheet counts as `cancel`.
    func ask(_ title: String, _ message: String, confirm: String, cancel: String) async -> Bool {
        await show(KPrompt(title: title, message: message, confirm: confirm, cancel: cancel))
    }

    /// Says something and waits until it is read.
    func tell(_ title: String, _ message: String) async {
        _ = await show(KPrompt(title: title, message: message, confirm: "OK", cancel: nil))
    }

    private func show(_ prompt: KPrompt) async -> Bool {
        await withCheckedContinuation { continuation in
            waiting.append((prompt, continuation))
            next()
            openWindowIfNeeded()
        }
    }

    /// The app goes on without windows: a prompt asked then opens one. Not at once, since at
    /// launch the window may be about to open by itself.
    private func openWindowIfNeeded() {
        guard hosts.isEmpty, let openWindow else { return }
        Task {
            try? await Task.sleep(for: .seconds(1))
            if hosts.isEmpty, !waiting.isEmpty { openWindow() }
        }
    }

    /// Shows the next prompt, once a window can. Until one opens, it waits.
    private func next() {
        guard current == nil, let front = hosts.last, !waiting.isEmpty else { return }
        let (prompt, continuation) = waiting.removeFirst()
        answer = continuation
        host = front
        current = prompt
    }

    func respond(_ confirmed: Bool) {
        guard let answer else { return }
        self.answer = nil
        current = nil
        host = nil
        answer.resume(returning: confirmed)
        next()
    }

    /// A window that can show prompts opened or came to the front.
    func windowInFront(_ id: UUID) {
        hosts.removeAll { $0 == id }
        hosts.append(id)
        next()
    }

    /// A window closed: what it was showing moves to another, or waits for one.
    func windowClosed(_ id: UUID) {
        hosts.removeAll { $0 == id }
        guard host == id, let prompt = current, let answer else { return }
        self.answer = nil
        current = nil
        host = nil
        waiting.insert((prompt, answer), at: 0)
        next()
    }
}

/// Shows the app's prompts over a window.
private struct KPromptHost: ViewModifier {
    @State private var id = UUID()
    @State private var prompts = KPrompts.shared
    @Environment(\.appearsActive) private var appearsActive

    func body(content: Content) -> some View {
        content
            .kSheet(item: Binding(get: { prompts.host == id ? prompts.current : nil },
                                  set: { if $0 == nil { prompts.respond(false) } }), width: 440) { prompt in
                VStack(alignment: .leading, spacing: KSpace.x5) {
                    KSheetHeader(title: prompt.title, message: prompt.message)
                        .textSelection(.enabled)
                    HStack(spacing: KSpace.x2) {
                        Spacer()
                        if let cancel = prompt.cancel {
                            KButton(cancel, kind: .secondary) { prompts.respond(false) }
                        }
                        KButton(prompt.confirm, kind: .primary) { prompts.respond(true) }
                            .keyboardShortcut(.defaultAction)
                    }
                }
            }
            .onAppear { prompts.windowInFront(id) }
            .onDisappear { prompts.windowClosed(id) }
            .onChange(of: appearsActive) { _, active in if active { prompts.windowInFront(id) } }
    }
}

extension View {
    /// Shows the prompts of `KPrompts` over this window while it is the one in front.
    func kPromptHost() -> some View {
        modifier(KPromptHost())
    }
}
