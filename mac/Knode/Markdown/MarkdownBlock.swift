import Foundation

/// A Markdown body split into the blocks the preview draws. Inline Markdown (emphasis, code, links)
/// stays in `text` and is rendered with `AttributedString(markdown:)`.
///
/// This is only for the preview; the core owns the real parser (`knode-md`).
enum MarkdownBlock: Equatable {
    case heading(level: Int, text: String)
    case paragraph(String)
    case quote(String)
    /// `level` is how deep the item is in its list, from 0.
    case bullet(String, checked: Bool?, level: Int = 0)
    case numbered(Int, String, level: Int = 0)
    case code(language: String?, text: String)
    case rule
    /// `![[name]]` on a line of its own: an attachment of the note shown where it is written,
    /// such as an image or a PDF.
    case embed(String)
    /// A GitHub table: its header cells and its rows, inline Markdown in each cell.
    case table(header: [String], rows: [[String]])
    /// An HTML `<img>` on a line of its own, such as a README banner: its description and
    /// address. The preview never loads it from the network; it shows a link to it.
    case image(alt: String, source: String)

    static func parse(_ markdown: String) -> [MarkdownBlock] {
        var blocks: [MarkdownBlock] = []
        var paragraph: [String] = []
        var quote: [String] = []
        var fence: (language: String?, lines: [String])?
        var table: [String] = []
        /// How far in each open level of the list starts.
        var indents: [Int] = []

        /// The level of the item on this line.
        func level(_ line: String) -> Int {
            let indent = line.prefix { $0 == " " || $0 == "\t" }.reduce(0) { $0 + ($1 == "\t" ? 4 : 1) }
            while let last = indents.last, indent < last { indents.removeLast() }
            // One space more is a slip of the hand and not a list inside.
            if indents.last.map({ indent >= $0 + 2 }) ?? true { indents.append(indent) }
            return indents.count - 1
        }

        /// Settles the pipe lines read so far: a table, or text that continues the paragraph above.
        func settleTable() {
            guard !table.isEmpty else { return }
            if let parsed = Self.table(table) {
                if !paragraph.isEmpty { blocks.append(.paragraph(joined(paragraph))) }
                paragraph = []
                blocks.append(parsed)
            } else {
                paragraph += table
            }
            table = []
        }

        func flush() {
            settleTable()
            if !paragraph.isEmpty { blocks.append(.paragraph(joined(paragraph))) }
            if !quote.isEmpty { blocks.append(.quote(joined(quote).trimmingCharacters(in: .newlines))) }
            paragraph = []
            quote = []
        }

        for rawLine in markdown.components(separatedBy: .newlines) {
            let line = rawLine.trimmingCharacters(in: .whitespaces)

            if var open = fence {
                if line.hasPrefix("```") {
                    blocks.append(.code(language: open.language, text: open.lines.joined(separator: "\n")))
                    fence = nil
                } else {
                    open.lines.append(rawLine)
                    fence = open
                }
                continue
            }

            // Text at the margin ends the list.
            if let first = rawLine.first, !first.isWhitespace, bullet(line, level: 0) == nil, numbered(line, level: 0) == nil { indents = [] }

            if line.hasPrefix("|") {
                // A table may interrupt a paragraph, as on GitHub; until it is one, the paragraph
                // above stays open so that pipe lines which are not a table continue it.
                if table.isEmpty, !quote.isEmpty { flush() }
                table.append(line)
                continue
            }
            settleTable()

            if line.hasPrefix("```") {
                flush()
                let language = line.dropFirst(3).trimmingCharacters(in: .whitespaces)
                fence = (language.isEmpty ? nil : language, [])
            } else if line.isEmpty {
                flush()
            } else if let heading = heading(line) {
                flush()
                blocks.append(heading)
            } else if let names = embeds(line) {
                flush()
                blocks += names.map(MarkdownBlock.embed)
            } else if line.hasPrefix("<"), let html = html(line) {
                flush()
                blocks += html
            } else if line.hasPrefix("<"), Self.tagsOnly(line) {
                // A line of HTML tags alone, such as `<p align="center">` or `</div>`: nothing to show.
                flush()
            } else if line == "---" || line == "***" || line == "___" {
                flush()
                blocks.append(.rule)
            } else if line.hasPrefix(">") {
                if !paragraph.isEmpty { flush() }
                quote.append(line.dropFirst().trimmingCharacters(in: .whitespaces))
            } else if bullet(line, level: 0) != nil, let item = bullet(line, level: level(rawLine)) {
                flush()
                blocks.append(item)
            } else if numbered(line, level: 0) != nil, let item = numbered(line, level: level(rawLine)) {
                flush()
                blocks.append(item)
            } else {
                if !quote.isEmpty { flush() }
                paragraph.append(line)
            }
        }
        if let open = fence {
            blocks.append(.code(language: open.language, text: open.lines.joined(separator: "\n")))
        }
        flush()
        return blocks
    }

    /// The lines of a paragraph as one text. Markdown joins them, because text wrapped by hand has to
    /// flow; but a line that ends well before the margin, with room for the next word, was ended on
    /// purpose, and stays a line, as people who write one thing under another expect.
    static func joined(_ lines: [String]) -> String {
        guard var text = lines.first else { return "" }
        for (line, next) in zip(lines, lines.dropFirst()) {
            let word = next.prefix { $0 != " " }
            if line.hasSuffix("\\") {
                text.removeLast()
                text += "\n"
            } else {
                text += line.count + 1 + word.count <= shortLine ? "\n" : " "
            }
            text += next
        }
        return text
    }

    /// The narrowest margin text is taken to be wrapped at.
    private static let shortLine = 60

    private static func heading(_ line: String) -> MarkdownBlock? {
        let hashes = line.prefix(while: { $0 == "#" }).count
        guard (1...6).contains(hashes) else { return nil }
        let rest = line.dropFirst(hashes)
        guard rest.first == " " else { return nil }
        return .heading(level: hashes, text: rest.trimmingCharacters(in: .whitespaces))
    }

    /// The names of a line made only of `![[name]]` embeds, or nil. What follows `|` in an embed,
    /// such as a size, is left out.
    static func embeds(_ line: String) -> [String]? {
        var names: [String] = []
        var rest = Substring(line)
        while true {
            rest = rest.drop(while: \.isWhitespace)
            if rest.isEmpty { break }
            guard rest.hasPrefix("![["), let close = rest.range(of: "]]") else { return nil }
            let inner = rest[rest.index(rest.startIndex, offsetBy: 3)..<close.lowerBound]
            let name = (inner.split(separator: "|", maxSplits: 1, omittingEmptySubsequences: false).first ?? inner)
                .trimmingCharacters(in: .whitespaces)
            guard !name.isEmpty, !name.contains("["), CrossReference.target(of: name) == nil else { return nil }
            names.append(name)
            rest = rest[close.upperBound...]
        }
        return names.isEmpty ? nil : names
    }

    /// A table from its lines, when the second is a delimiter row such as `|---|:--:|`.
    static func table(_ lines: [String]) -> MarkdownBlock? {
        guard lines.count >= 2 else { return nil }
        let delimiter = cells(lines[1])
        guard !delimiter.isEmpty, delimiter.allSatisfy({ cell in
            !cell.isEmpty && cell.allSatisfy { "-:".contains($0) } && cell.contains("-")
        }) else { return nil }
        let header = cells(lines[0])
        let rows = lines.dropFirst(2).map { row in
            let values = cells(row)
            return (0..<header.count).map { $0 < values.count ? values[$0] : "" }
        }
        return .table(header: header, rows: rows)
    }

    /// The cells of a table row, trimmed; `\|` stays in the cell as `|`.
    static func cells(_ line: String) -> [String] {
        var row = line.trimmingCharacters(in: .whitespaces)
        if row.hasPrefix("|") { row.removeFirst() }
        if row.hasSuffix("|"), !row.hasSuffix("\\|") { row.removeLast() }
        var cells: [String] = []
        var cell = ""
        var escaped = false
        for character in row {
            if escaped {
                cell.append(character == "|" ? "|" : "\\\(character)")
                escaped = false
            } else if character == "\\" {
                escaped = true
            } else if character == "|" {
                cells.append(cell.trimmingCharacters(in: .whitespaces))
                cell = ""
            } else {
                cell.append(character)
            }
        }
        if escaped { cell.append("\\") }
        cells.append(cell.trimmingCharacters(in: .whitespaces))
        return cells
    }

    /// The `<img>` tags of a line of HTML, or nil when it has none.
    static func html(_ line: String) -> [MarkdownBlock]? {
        var images: [MarkdownBlock] = []
        var rest = Substring(line)
        while let open = rest.range(of: "<img", options: .caseInsensitive) {
            guard let close = rest[open.upperBound...].range(of: ">") else { break }
            let tag = rest[open.lowerBound..<close.upperBound]
            if let source = attribute("src", in: tag) {
                images.append(.image(alt: attribute("alt", in: tag) ?? "", source: source))
            }
            rest = rest[close.upperBound...]
        }
        return images.isEmpty ? nil : images
    }

    /// Whether a line is made only of HTML tags, with no text between them. An autolink such as
    /// `<https://knode.md>` is not a tag: it is text the preview shows.
    static func tagsOnly(_ line: String) -> Bool {
        var text = ""
        var tag: String?
        for character in line {
            if var open = tag {
                if character == ">" {
                    guard isTag(open) else { return false }
                    tag = nil
                } else {
                    open.append(character)
                    tag = open
                }
            } else if character == "<" {
                tag = ""
            } else {
                text.append(character)
            }
        }
        return tag == nil && text.trimmingCharacters(in: .whitespaces).isEmpty && line.contains(">")
    }

    /// Whether the inside of `<...>` is an HTML tag (`p align="center"`, `/div`, `br/`, `!-- note --`)
    /// rather than an autolink (`https://knode.md`, `name@example.com`).
    private static func isTag(_ inner: String) -> Bool {
        if inner.hasPrefix("!") { return true }
        let name = (inner.hasPrefix("/") ? inner.dropFirst() : Substring(inner))
            .prefix(while: { !$0.isWhitespace && $0 != "/" })
        guard let first = name.first, first.isLetter else { return false }
        return name.allSatisfy { $0.isLetter || $0.isNumber || $0 == "-" }
    }

    private static func attribute(_ name: String, in tag: Substring) -> String? {
        for quote in ["\"", "'"] {
            if let start = tag.range(of: "\(name)=\(quote)", options: .caseInsensitive),
               let end = tag[start.upperBound...].range(of: quote) {
                return String(tag[start.upperBound..<end.lowerBound])
            }
        }
        return nil
    }

    private static func bullet(_ line: String, level: Int) -> MarkdownBlock? {
        guard let marker = line.first, "-*+".contains(marker), line.dropFirst().first == " " else { return nil }
        let text = line.dropFirst(2)
        for (box, checked) in [("[ ] ", false), ("[x] ", true), ("[X] ", true)] where text.hasPrefix(box) {
            return .bullet(String(text.dropFirst(box.count)), checked: checked, level: level)
        }
        return .bullet(String(text), checked: nil, level: level)
    }

    private static func numbered(_ line: String, level: Int) -> MarkdownBlock? {
        let digits = line.prefix(while: \.isNumber)
        guard !digits.isEmpty, let number = Int(digits) else { return nil }
        let rest = line.dropFirst(digits.count)
        guard rest.hasPrefix(". ") || rest.hasPrefix(") ") else { return nil }
        return .numbered(number, String(rest.dropFirst(2)), level: level)
    }
}

enum InlineMarkdown {
    /// Inline Markdown as an attributed string. `[[Title]]` links become `knode://node/Title` links
    /// so the preview can follow them. References to notes of other spaces are links when their
    /// target is in `followed`, and the author's words alone when it is not.
    static func render(_ text: String, followed: Set<CrossReference.Target> = []) -> AttributedString {
        let linked = wikiLinks(in: text, followed: followed)
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        return (try? AttributedString(markdown: linked, options: options)) ?? AttributedString(text)
    }

    /// Rewrites `[[Title]]` as a Markdown link to `knode://node/<Title>`.
    static func wikiLinks(in text: String, followed: Set<CrossReference.Target> = []) -> String {
        // Odd segments are inline code, where `[[...]]` stays as written.
        text.components(separatedBy: "`").enumerated()
            .map { index, segment in index.isMultiple(of: 2) ? linkSegment(segment, followed: followed) : segment }
            .joined(separator: "`")
    }

    private static func linkSegment(_ text: String, followed: Set<CrossReference.Target>) -> String {
        var output = ""
        var rest = Substring(text)
        while let open = rest.range(of: "[["), let close = rest[open.upperBound...].range(of: "]]") {
            output += rest[..<open.lowerBound]
            // `[[Title|shown text]]` links to Title and reads as the text after the bar.
            let inner = rest[open.upperBound..<close.lowerBound]
            let parts = inner.split(separator: "|", maxSplits: 1, omittingEmptySubsequences: false)
            let title = String(parts[0])
            if let target = CrossReference.target(of: title) {
                if output.hasSuffix("!") { output.removeLast() }
                let words = parts.count > 1 ? parts[1].trimmingCharacters(in: .whitespaces) : ""
                let shown = words.isEmpty ? CrossReference.noWords : words
                output += followed.contains(target) ? "[\(shown)\(CrossReference.sign)](\(target.url))" : shown
                rest = rest[close.upperBound...]
                continue
            }
            let shown = parts.count > 1 && !parts[1].isEmpty ? String(parts[1]) : title
            let escaped = title.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? title
            output += "[\(shown)](knode://node/\(escaped))"
            rest = rest[close.upperBound...]
        }
        return output + rest
    }

    /// The title a `knode://node/<Title>` link points to.
    static func linkedTitle(_ url: URL) -> String? {
        guard url.scheme == "knode", url.host() == "node" else { return nil }
        let path = url.path(percentEncoded: false)
        return path.hasPrefix("/") ? String(path.dropFirst()) : path
    }
}

/// A reference to a note of another space, `[[knode:<space id>/<note id>|words]]`. The text has the
/// ids and the words its author wrote; the title and the name of the space are read, by who can
/// read both spaces, when it is shown.
public struct CrossReference: Hashable, Sendable {
    /// The two ids.
    struct Target: Hashable, Sendable {
        var space: String
        var node: String

        var url: String { "knode://reference/\(space)/\(node)" }
    }

    var target: Target
    /// The name of the other space.
    var spaceName: String
    /// Where it is.
    var spaceURL: URL
    /// The title of the note now.
    var title: String

    /// What a link to another space carries after its words, in the text's own font.
    static let sign = "\u{202F}\u{2197}\u{FE0E}"
    /// What a reference without words is shown as.
    static let noWords = "…"

    /// The ids in the destination of a link, or nil when it is no reference.
    static func target(of destination: String) -> Target? {
        var text = Substring(destination.trimmingCharacters(in: .whitespaces))
        while text.last == "\\" { text.removeLast() }
        guard text.hasPrefix("knode:") else { return nil }
        let ids = text.dropFirst(6).split(separator: "/", omittingEmptySubsequences: false)
        guard ids.count == 2, ids.allSatisfy({ $0.count == 26 && $0.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber) } }) else { return nil }
        return Target(space: ids[0].uppercased(), node: ids[1].uppercased())
    }

    /// The target of a `knode://reference/<space>/<note>` link of the preview.
    static func target(of url: URL) -> Target? {
        guard url.scheme == "knode", url.host() == "reference" else { return nil }
        return target(of: "knode:" + url.path(percentEncoded: false).dropFirst())
    }

    /// `text` with only the words of its references, for the rows of a list.
    static func hidden(in text: String) -> String {
        guard text.contains("[[knode:") else { return text }
        return text.replacing(/!?\[\[knode:[0-9A-Za-z]{26}\/[0-9A-Za-z]{26}\s*(?:\\*\|(.*?))?\]\]/.dotMatchesNewlines()) { match in
            let words = match.output.1.map { $0.trimmingCharacters(in: .whitespaces) } ?? ""
            return words.isEmpty ? noWords : words
        }
    }
}
