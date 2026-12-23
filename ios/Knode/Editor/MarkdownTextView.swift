import SwiftUI
import UIKit

/// What the bar over the keyboard asks of the text view.
@MainActor
@Observable
final class EditorController {
    @ObservationIgnored fileprivate(set) weak var view: UITextView?
    /// What is typed after an open `[[`, or nil: the bar offers notes to link.
    fileprivate(set) var linkQuery: String?
    fileprivate(set) var isFocused = false

    func endEditing() { view?.resignFirstResponder() }
    func focus() { view?.becomeFirstResponder() }

    /// Puts `mark` on both sides of the selection, or takes it off.
    func wrap(_ mark: String) {
        guard let view else { return }
        let text = view.text as NSString
        let range = view.selectedRange
        let count = (mark as NSString).length
        let selected = text.substring(with: range)
        if range.location >= count, NSMaxRange(range) + count <= text.length,
           text.substring(with: NSRange(location: range.location - count, length: count)) == mark,
           text.substring(with: NSRange(location: NSMaxRange(range), length: count)) == mark {
            replace(NSRange(location: range.location - count, length: range.length + 2 * count), with: selected, select: NSRange(location: range.location - count, length: range.length))
        } else {
            replace(range, with: mark + selected + mark, select: NSRange(location: range.location + count, length: range.length))
        }
    }

    /// Puts a marker at the start of the line of the cursor, instead of the one it has, or takes the
    /// same one off.
    func line(_ marker: String) {
        guard let view else { return }
        let text = view.text as NSString
        let line = text.lineRange(for: NSRange(location: view.selectedRange.location, length: 0))
        let content = text.substring(with: line)
        let old = MarkdownLines.marker(of: content)
        let new = old == marker ? "" : marker
        let cursor = max(line.location, view.selectedRange.location - (old as NSString).length) + (new as NSString).length
        replace(NSRange(location: line.location, length: (old as NSString).length), with: new, select: NSRange(location: cursor, length: 0))
    }

    /// Puts text on lines of its own at the cursor.
    func insertBlock(_ block: String) {
        guard let view, !block.isEmpty else { return }
        let text = view.text as NSString
        let range = view.selectedRange
        let before = range.location == 0 ? "" : text.substring(to: range.location).hasSuffix("\n") ? "" : "\n\n"
        insert(before + block + "\n")
    }

    func insert(_ string: String) {
        guard let view else { return }
        let range = view.selectedRange
        replace(range, with: string, select: NSRange(location: range.location + (string as NSString).length, length: 0))
    }

    /// Finishes the `[[` being typed with the title of a note.
    func completeLink(_ title: String) {
        guard let view, let range = MarkdownLines.openLink(in: view.text as NSString, at: view.selectedRange.location) else { return }
        replace(range, with: title + "]]", select: NSRange(location: range.location + (title as NSString).length + 2, length: 0))
        linkQuery = nil
    }

    /// Through `replace(_:withText:)`, so it is one step for Undo and the delegate hears of it.
    private func replace(_ range: NSRange, with text: String, select: NSRange) {
        guard let view, let start = view.position(from: view.beginningOfDocument, offset: range.location),
              let end = view.position(from: start, offset: range.length),
              let textRange = view.textRange(from: start, to: end) else { return }
        view.replace(textRange, withText: text)
        view.selectedRange = select
        UISelectionFeedbackGenerator().selectionChanged()
    }
}

/// The parts of the lines of a Markdown source the editor acts on.
enum MarkdownLines {
    /// The marker a line starts with: a heading, a list item, a task or a quote.
    static func marker(of line: String) -> String {
        let pattern = /^(#{1,6} |[-*+] \[[ xX]\] |[-*+] |\d+[.)] |> )/
        return line.prefixMatch(of: pattern).map { String($0.output.1) } ?? ""
    }

    /// What Return types at the end of a list item: the next item, or nil for a plain line break.
    /// An empty item ends the list instead (`""`).
    static func continuation(of line: String) -> String? {
        let indent = line.prefix { $0 == " " || $0 == "\t" }
        let rest = String(line.dropFirst(indent.count))
        let marker = marker(of: rest)
        guard !marker.isEmpty, !marker.hasPrefix("#") else { return nil }
        if rest.dropFirst(marker.count).trimmingCharacters(in: .whitespaces).isEmpty { return "" }
        if let number = Int(marker.prefix { $0.isNumber }) { return "\(indent)\(number + 1)\(marker.drop { $0.isNumber })" }
        return indent + marker.replacing(/\[[xX]\]/, with: "[ ]")
    }

    /// The range after an open `[[` up to the cursor, on the same line.
    static func openLink(in text: NSString, at cursor: Int) -> NSRange? {
        guard cursor <= text.length else { return nil }
        let line = text.lineRange(for: NSRange(location: cursor, length: 0))
        let before = text.substring(with: NSRange(location: line.location, length: cursor - line.location)) as NSString
        let open = before.range(of: "[[", options: .backwards)
        guard open.location != NSNotFound else { return nil }
        let typed = before.substring(from: NSMaxRange(open))
        guard !typed.contains("]]"), !typed.contains("|") else { return nil }
        return NSRange(location: line.location + NSMaxRange(open), length: (typed as NSString).length)
    }
}

/// The Markdown source of a note, coloured as it is typed.
struct MarkdownTextView: UIViewRepresentable {
    @Binding var text: String
    var controller: EditorController
    /// Files dropped or pasted into the text.
    var onFiles: ([URL]) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> UITextView {
        let view = PastingTextView(usingTextLayoutManager: true)
        view.onFiles = onFiles
        view.delegate = context.coordinator
        view.backgroundColor = .clear
        view.textContainerInset = UIEdgeInsets(top: 8, left: 15, bottom: 24, right: 15)
        view.alwaysBounceVertical = true
        view.keyboardDismissMode = .interactive
        view.adjustsFontForContentSizeCategory = false
        // Curly quotes and long dashes break Markdown.
        view.smartQuotesType = .no
        view.smartDashesType = .no
        view.tintColor = UIColor(Color.kIndigo)
        view.accessibilityLabel = String(localized: "Text of the note")
        view.accessibilityIdentifier = "body"
        view.text = text
        MarkdownColours.apply(to: view)
        controller.view = view
        view.registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (view: PastingTextView, _) in MarkdownColours.apply(to: view) }
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        context.coordinator.parent = self
        // Text being composed (Japanese, dictation) is never written over.
        guard view.text != text, view.markedTextRange == nil else { return }
        let selection = view.selectedRange
        view.text = text
        MarkdownColours.apply(to: view)
        view.selectedRange = NSRange(location: min(selection.location, (text as NSString).length), length: 0)
    }

    @MainActor
    final class Coordinator: NSObject, UITextViewDelegate {
        var parent: MarkdownTextView
        init(_ parent: MarkdownTextView) { self.parent = parent }

        func textViewDidBeginEditing(_ view: UITextView) { parent.controller.isFocused = true }
        func textViewDidEndEditing(_ view: UITextView) {
            parent.controller.isFocused = false
            parent.controller.linkQuery = nil
        }

        func textViewDidChange(_ view: UITextView) {
            guard view.markedTextRange == nil else { return }
            MarkdownColours.apply(to: view)
            parent.text = view.text
        }

        func textViewDidChangeSelection(_ view: UITextView) {
            let text = view.text as NSString
            let query = view.isFirstResponder && view.selectedRange.length == 0
                ? MarkdownLines.openLink(in: text, at: view.selectedRange.location).map(text.substring(with:)) : nil
            if parent.controller.linkQuery != query { parent.controller.linkQuery = query }
        }

        func textView(_ view: UITextView, shouldChangeTextIn range: NSRange, replacementText string: String) -> Bool {
            guard string == "\n", range.length == 0 else { return true }
            let text = view.text as NSString
            let line = text.lineRange(for: range)
            let content = text.substring(with: line).trimmingCharacters(in: .newlines)
            // Only at the end of the line: in the middle, Return just splits it.
            guard range.location == line.location + (content as NSString).length,
                  let next = MarkdownLines.continuation(of: content) else { return true }
            if next.isEmpty {
                replace(NSRange(location: line.location, length: (content as NSString).length), with: "", in: view)
            } else {
                replace(range, with: "\n" + next, in: view)
            }
            return false
        }

        private func replace(_ range: NSRange, with string: String, in view: UITextView) {
            guard let start = view.position(from: view.beginningOfDocument, offset: range.location),
                  let end = view.position(from: start, offset: range.length),
                  let textRange = view.textRange(from: start, to: end) else { return }
            view.replace(textRange, withText: string)
        }
    }
}

/// A text view that takes pictures from the clipboard as attachments.
private final class PastingTextView: UITextView {
    var onFiles: (([URL]) -> Void)?

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        if action == #selector(paste(_:)), UIPasteboard.general.hasImages { return isEditable }
        return super.canPerformAction(action, withSender: sender)
    }

    override func paste(_ sender: Any?) {
        guard UIPasteboard.general.hasImages, !UIPasteboard.general.hasStrings,
              let data = UIPasteboard.general.image?.pngData() else { return super.paste(sender) }
        let file = FileManager.default.temporaryDirectory.appending(path: "\(UUID().uuidString.prefix(8)).png")
        if (try? data.write(to: file)) != nil { onFiles?([file]) }
    }
}

/// The colours of a Markdown source, from the same reader of the syntax as the Mac app.
@MainActor
enum MarkdownColours {
    static func apply(to view: UITextView) {
        let storage = view.textStorage
        let text = storage.string as NSString
        let whole = NSRange(location: 0, length: text.length)
        let paragraph = NSMutableParagraphStyle()
        paragraph.lineSpacing = 5
        let body = KFont.ui("Geist-Regular", 17, .body)
        let base: [NSAttributedString.Key: Any] = [.font: body, .foregroundColor: UIColor(Color.kText), .paragraphStyle: paragraph]
        view.typingAttributes = base
        let fonts = Fonts(bold: KFont.ui("Geist-Bold", 17, .body), semibold: KFont.ui("Geist-SemiBold", 17, .body), title: KFont.ui("Geist-SemiBold", 20, .title3), mono: KFont.ui("GeistMono-Regular", 16, .body))
        storage.beginEditing()
        storage.setAttributes(base, range: whole)
        var state = MarkdownLineState.normal
        var position = 0
        var first = true
        while position < text.length {
            let range = text.lineRange(for: NSRange(location: position, length: 0))
            let line = text.substring(with: range).trimmingCharacters(in: .newlines) as NSString
            let read = MarkdownSyntax.tokenize(line, from: state, isFirstLine: first)
            for token in read.tokens {
                storage.addAttributes(attributes(token.kind, fonts), range: NSRange(location: range.location + token.range.location, length: token.range.length))
            }
            state = read.state
            first = false
            position = NSMaxRange(range)
        }
        storage.endEditing()
    }

    private struct Fonts { var bold, semibold, title, mono: UIFont }

    private static func attributes(_ kind: MarkdownSyntax.Kind, _ fonts: Fonts) -> [NSAttributedString.Key: Any] {
        let muted = UIColor(Color.kMuted), indigo = UIColor(Color.kIndigo)
        return switch kind {
        case .heading(let level): [.font: level <= 2 ? fonts.title : fonts.semibold]
        case .marker, .frontmatter, .rule, .quote: [.foregroundColor: muted]
        case .bold: [.font: fonts.bold]
        case .italic: [.obliqueness: 0.18]
        case .strikethrough: [.strikethroughStyle: NSUnderlineStyle.single.rawValue]
        case .done: [.foregroundColor: muted, .strikethroughStyle: NSUnderlineStyle.single.rawValue]
        case .code, .codeBlock: [.font: fonts.mono]
        case .link, .wikiLink: [.underlineStyle: NSUnderlineStyle.single.rawValue, .underlineColor: indigo]
        case .listMarker, .checkbox: [.foregroundColor: indigo, .font: fonts.semibold]
        case .tag: [.backgroundColor: indigo.withAlphaComponent(0.16)]
        }
    }
}
