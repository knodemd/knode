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
    /// Starts writing, at a place of the text when one is given.
    func focus(at place: Int? = nil) {
        guard let view else { return }
        view.becomeFirstResponder()
        guard let place else { return }
        view.selectedRange = NSRange(location: min(place, (view.text as NSString).length), length: 0)
        view.scrollRangeToVisible(view.selectedRange)
    }

    /// How far down the text the cursor is, from 0 to 1.
    var place: Double? {
        guard let view, let length = view.text.map({ ($0 as NSString).length }), length > 0 else { return nil }
        return Double(view.selectedRange.location) / Double(length)
    }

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
    var text: String
    /// The pictures of the note by the name of their file, shown under the lines that name them.
    var pictures: [String: UIImage]
    var controller: EditorController
    /// What was typed, and the text it was typed over.
    var onType: (_ text: String, _ shown: String) -> Void
    var onComposing: (Bool) -> Void
    /// Files dropped or pasted into the text.
    var onFiles: ([URL]) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> UITextView {
        let view = PastingTextView()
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
        view.tintColor = UIColor(Color.kBrand)
        view.accessibilityLabel = String(localized: "Text of the note")
        view.accessibilityIdentifier = "body"
        view.text = text
        view.pictures = pictures
        MarkdownColours.apply(to: view)
        // After the text is in, so it hears only of what is typed.
        view.textStorage.delegate = context.coordinator
        context.coordinator.shown = text
        controller.view = view
        view.registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (view: PastingTextView, _) in MarkdownColours.apply(to: view) }
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        context.coordinator.parent = self
        // Text being composed (Japanese, dictation) is never written over.
        guard view.markedTextRange == nil, let view = view as? PastingTextView else { return }
        let hasNewPictures = view.pictures != pictures
        view.pictures = pictures
        if context.coordinator.shown != text {
            // The cursor stays with the words it was at, whatever someone else changed around them.
            let selection = TextDiff.transform(view.selectedRange, through: TextDiff.patches(from: view.text, to: text))
            let length = (text as NSString).length
            view.text = text
            context.coordinator.shown = text
            MarkdownColours.apply(to: view)
            view.selectedRange = NSRange(location: max(0, min(selection.location, length)), length: 0)
        } else if hasNewPictures {
            MarkdownColours.apply(to: view)
        }
    }

    @MainActor
    final class Coordinator: NSObject, UITextViewDelegate, @preconcurrency NSTextStorageDelegate {
        var parent: MarkdownTextView
        /// The text of the view as the note last knew it.
        var shown = ""
        /// What changed since the last colouring.
        private var edited: NSRange?
        /// The line of the cursor, whose marks show in full.
        private var line = NSRange(location: NSNotFound, length: 0)
        init(_ parent: MarkdownTextView) { self.parent = parent }

        func textViewDidBeginEditing(_ view: UITextView) {
            parent.controller.isFocused = true
            follow(view)
        }

        func textViewDidEndEditing(_ view: UITextView) {
            parent.controller.isFocused = false
            parent.controller.linkQuery = nil
            parent.onComposing(false)
            follow(view)
        }

        func textStorage(_ storage: NSTextStorage, didProcessEditing mask: NSTextStorage.EditActions, range: NSRange, changeInLength delta: Int) {
            guard mask.contains(.editedCharacters) else { return }
            guard let old = edited else { edited = range; return }
            let start = min(old.location, range.location)
            edited = NSRange(location: start, length: max(NSMaxRange(old) + max(delta, 0), NSMaxRange(range)) - start)
        }

        func textViewDidChange(_ view: UITextView) {
            let isComposing = view.markedTextRange != nil
            parent.onComposing(isComposing)
            // What is being composed is kept as it stands: the app may be left in the middle of it.
            let text = view.text ?? ""
            parent.onType(text, shown)
            shown = text
            // New colours would end the composition.
            guard !isComposing else { return }
            if let edited { MarkdownColours.update(view, edited: edited) }
            edited = nil
        }

        /// Shows in full the marks of the line the cursor came to, and quiets those it left.
        private func follow(_ view: UITextView) {
            guard view.markedTextRange == nil, edited == nil else { return }
            let text = view.text as NSString
            let now = view.isFirstResponder ? text.lineRange(for: view.selectedRange) : NSRange(location: NSNotFound, length: 0)
            guard now != line else { return }
            if line.location <= text.length { MarkdownColours.update(view, edited: NSRange(location: line.location, length: 0)) }
            if now.location != NSNotFound { MarkdownColours.update(view, edited: now) }
            line = now
        }

        func textViewDidChangeSelection(_ view: UITextView) {
            follow(view)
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
final class PastingTextView: UITextView {
    var onFiles: (([URL]) -> Void)?
    var pictures: [String: UIImage] = [:]
    /// The lines that name a picture, found again after a change.
    fileprivate var pictureLines: [(name: String, range: NSRange)]?
    private var shownPictures: [UIImageView] = []

    /// Not `init(usingTextLayoutManager:)`, which leaves the properties of a subclass without their
    /// first values. Without a container of its own a text view uses TextKit 2 all the same.
    init() { super.init(frame: .zero, textContainer: nil) }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    /// The room a picture takes in the text.
    fileprivate func size(of picture: UIImage) -> CGSize {
        let width = max(80, bounds.width - textContainerInset.left - textContainerInset.right - 2 * textContainer.lineFragmentPadding)
        let scale = min(1, width / picture.size.width, 260 / picture.size.height)
        return CGSize(width: picture.size.width * scale, height: picture.size.height * scale)
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        if width != bounds.width {
            width = bounds.width
            if !pictures.isEmpty { MarkdownColours.apply(to: self) }
        }
        placePictures()
    }

    private var width: CGFloat = 0

    private func placePictures() {
        if pictureLines == nil {
            var lines: [(String, NSRange)] = []
            if !pictures.isEmpty {
                textStorage.enumerateAttribute(.knodePicture, in: NSRange(location: 0, length: textStorage.length)) { name, range, _ in
                    if let name = name as? String { lines.append((name, range)) }
                }
            }
            pictureLines = lines
        }
        let lines = pictureLines ?? []
        while shownPictures.count > lines.count { shownPictures.removeLast().removeFromSuperview() }
        var last: CGFloat = 0
        for (index, line) in lines.enumerated() {
            guard let picture = pictures[line.name], let start = position(from: beginningOfDocument, offset: line.range.location) else { continue }
            if index == shownPictures.count {
                let view = UIImageView()
                view.layer.cornerRadius = 10
                view.clipsToBounds = true
                view.contentMode = .scaleAspectFit
                view.isAccessibilityElement = true
                view.accessibilityTraits = .image
                addSubview(view)
                shownPictures.append(view)
            }
            let view = shownPictures[index]
            if view.image !== picture { view.image = picture }
            view.accessibilityLabel = line.name
            let caret = caretRect(for: start)
            view.frame = CGRect(origin: CGPoint(x: textContainerInset.left + textContainer.lineFragmentPadding, y: caret.maxY + 8), size: size(of: picture))
            // Under the last line there is no paragraph after which to leave room.
            if NSMaxRange(line.range) == textStorage.length { last = view.frame.height + 16 }
        }
        if textContainerInset.bottom != 24 + last { textContainerInset.bottom = 24 + last }
    }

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

extension NSAttributedString.Key {
    /// How a line starts, on every character of it: in the frontmatter, in code or in plain text.
    fileprivate static let knodeLineStart = NSAttributedString.Key("knodeLineStart")
    /// The name of the picture shown under a line.
    fileprivate static let knodePicture = NSAttributedString.Key("knodePicture")
}

/// The colours of a Markdown source, from the same reader of the syntax as the Mac app.
@MainActor
enum MarkdownColours {
    /// Colours the whole text.
    static func apply(to view: UITextView) { colour(view, nil) }

    /// Colours the lines of `edited`, and those after them only while how they start changed, such
    /// as after opening a block of code. A key costs the same in a short note and in a long one.
    static func update(_ view: UITextView, edited: NSRange) { colour(view, edited) }

    private static func colour(_ view: UITextView, _ edited: NSRange?) {
        let storage = view.textStorage
        let text = storage.string as NSString
        let look = Look()
        view.typingAttributes = look.base
        var position = 0
        var state = MarkdownLineState.normal
        let last = edited.map { min(NSMaxRange($0), text.length) } ?? text.length
        if let edited {
            position = text.lineRange(for: NSRange(location: min(edited.location, text.length), length: 0)).location
            if position > 0 {
                let before = text.lineRange(for: NSRange(location: position - 1, length: 0))
                let start = storage.attribute(.knodeLineStart, at: before.location, effectiveRange: nil) as? MarkdownLineState ?? .normal
                state = MarkdownSyntax.tokenize(line(text, before), from: start, isFirstLine: before.location == 0).state
            }
        }
        // Without a cursor no line shows its marks in full.
        let cursor = view.isFirstResponder ? view.selectedRange.location : -1
        let pasting = view as? PastingTextView
        storage.beginEditing()
        while position < text.length {
            let range = text.lineRange(for: NSRange(location: position, length: 0))
            if position > last, storage.attribute(.knodeLineStart, at: position, effectiveRange: nil) as? MarkdownLineState == state { break }
            let line = line(text, range)
            let ends = NSMaxRange(range) == text.length && !text.hasSuffix("\n")
            let isCurrent = NSLocationInRange(cursor, range) || (ends && cursor == text.length)
            var attributes = look.base
            attributes[.knodeLineStart] = state
            if case .normal = state, line.hasPrefix("![["), let pasting, let names = MarkdownBlock.embeds(line as String),
               names.count == 1, let picture = pasting.pictures[names[0]] {
                attributes[.knodePicture] = names[0]
                attributes[.paragraphStyle] = look.paragraph(after: pasting.size(of: picture).height + 16)
            }
            storage.setAttributes(attributes, range: range)
            let read = MarkdownSyntax.tokenize(line, from: state, isFirstLine: position == 0)
            for token in read.tokens {
                storage.addAttributes(look.attributes(token.kind, isCurrent), range: NSRange(location: range.location + token.range.location, length: token.range.length))
            }
            if case .normal = state, line.hasPrefix("|") { table(line, at: range.location, storage, look, isCurrent) }
            state = read.state
            position = NSMaxRange(range)
        }
        storage.endEditing()
        pasting?.pictureLines = nil
        pasting?.setNeedsLayout()
    }

    private static func line(_ text: NSString, _ range: NSRange) -> NSString {
        text.substring(with: range).trimmingCharacters(in: .newlines) as NSString
    }

    /// The bars of a table are quiet, and so is the row that only draws a line.
    private static func table(_ line: NSString, at start: Int, _ storage: NSTextStorage, _ look: Look, _ isCurrent: Bool) {
        let mark: [NSAttributedString.Key: Any] = [.foregroundColor: isCurrent ? look.muted : look.quiet]
        if line.trimmingCharacters(in: CharacterSet(charactersIn: "|-: ")).isEmpty {
            storage.addAttributes(mark, range: NSRange(location: start, length: line.length))
            return
        }
        for index in 0..<line.length where line.character(at: index) == 0x7C {
            storage.addAttributes(mark, range: NSRange(location: start + index, length: 1))
        }
    }

    private struct Look {
        let bold = KFont.ui(Theme.Typeface.text(.bold), 17, .body), semibold = KFont.ui(Theme.Typeface.text(.semibold), 17, .body)
        let title = KFont.ui(Theme.Typeface.text(.semibold), 20, .title3), mono = KFont.ui(Theme.Typeface.code, 16, .body)
        let muted = UIColor(Theme.muted), brand = UIColor(Theme.brand)
        /// Marks away from the cursor: there, and out of the way.
        let quiet = UIColor(Theme.muted).withAlphaComponent(0.45)
        var base: [NSAttributedString.Key: Any] = [:]

        init() {
            base = [.font: KFont.ui(Theme.Typeface.text(.regular), 17, .body), .foregroundColor: UIColor(Theme.text), .paragraphStyle: paragraph(after: 0)]
        }

        func paragraph(after: CGFloat) -> NSParagraphStyle {
            let style = NSMutableParagraphStyle()
            style.lineSpacing = 5
            style.paragraphSpacing = after
            return style
        }

        func attributes(_ kind: MarkdownSyntax.Kind, _ isCurrent: Bool) -> [NSAttributedString.Key: Any] {
            switch kind {
            case .heading(let level): [.font: level <= 2 ? title : semibold]
            case .marker, .rule: [.foregroundColor: isCurrent ? muted : quiet]
            case .frontmatter, .quote: [.foregroundColor: muted]
            case .bold: [.font: bold]
            case .italic: [.obliqueness: 0.18]
            case .strikethrough: [.strikethroughStyle: NSUnderlineStyle.single.rawValue]
            case .done: [.foregroundColor: muted, .strikethroughStyle: NSUnderlineStyle.single.rawValue]
            case .code, .codeBlock: [.font: mono]
            case .link, .wikiLink: [.underlineStyle: NSUnderlineStyle.single.rawValue, .underlineColor: brand]
            case .listMarker, .checkbox: [.foregroundColor: brand, .font: semibold]
            case .tag: [.backgroundColor: brand.withAlphaComponent(0.16)]
            }
        }
    }
}
