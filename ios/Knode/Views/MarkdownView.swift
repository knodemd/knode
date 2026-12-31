import SwiftUI

extension EnvironmentValues {
    /// The references to notes of other spaces that lead somewhere: the rest are only their words.
    @Entry var followedReferences: Set<CrossReference.Target> = []
}

/// A Markdown body drawn as native text, block by block.
struct MarkdownView: View {
    var markdown: String
    /// The note it belongs to: its attachments are shown and its tasks can be ticked. Without one,
    /// as in an old version, it only reads.
    var note: NoteModel?
    @Environment(\.followedReferences) private var followed

    private struct Item: Identifiable {
        var id: Int
        var block: MarkdownBlock
        /// Which task of the note it is, for its checkbox.
        var task: Int?
        /// Where the editor puts the cursor after a tap on it.
        var place = 0
        var isFirst: Bool { id == 0 }
        /// Text, that a tap starts to edit; files and pictures open instead.
        var opensEditor: Bool {
            switch block {
            case .embed, .image, .rule: false
            default: true
            }
        }
    }

    private var items: [Item] {
        var tasks = 0
        let blocks = MarkdownBlock.parse(markdown)
        let places = note == nil ? [] : BlockPlaces.find(blocks, in: markdown)
        return blocks.enumerated().map { index, block in
            var item = Item(id: index, block: block)
            if index < places.count { item.place = places[index] }
            if case .bullet(_, .some, _) = block { item.task = tasks; tasks += 1 }
            return item
        }
    }

    var body: some View {
        LazyVStack(alignment: .leading, spacing: 14) {
            ForEach(items) { item in
                if note != nil, item.task == nil, item.opensEditor {
                    view(item).frame(maxWidth: .infinity, alignment: .leading).contentShape(.rect).onTapGesture { edit(at: item.place) }
                } else { view(item) }
            }
        }
        .textSelection(.enabled)
    }

    @ViewBuilder private func view(_ item: Item) -> some View {
        switch item.block {
        case .heading(let level, let text):
            Text(Inline.text(text, followed: followed))
                .font(level == 1 ? KFont.text(.title2, .semibold) : level == 2 ? KFont.text(.title3, .semibold) : KFont.text(.body, .semibold))
                .padding(.top, item.isFirst ? 0 : level <= 2 ? 16 : 8)
                .accessibilityAddTraits(.isHeader)
        case .paragraph(let text):
            paragraph(text)
        case .quote(let text):
            paragraph(text)
                .foregroundStyle(Color.kMuted)
                .padding(.leading, 16)
                .overlay(alignment: .leading) { Rectangle().fill(Color.kBrand).frame(width: 3) }
        case .bullet(let text, nil, let level):
            row(level) { Rectangle().fill(Color.kBrand).frame(width: 5, height: 5).offset(y: -4) } text: { paragraph(text) }
        case .bullet(let text, let checked?, let level):
            if note == nil { task(text, checked, level) } else {
                Button {
                    if let task = item.task { Task { await note?.toggleTask(task) } }
                } label: { task(text, checked, level).contentShape(.rect) }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(checked ? .isSelected : [])
                    .accessibilityHint(checked ? "Marks it as still to do" : "Marks it as done")
            }
        case .numbered(let number, let text, let level):
            row(level) {
                Text(verbatim: "\(number).").font(KFont.text(.body, .medium)).foregroundStyle(Color.kMuted).monospacedDigit()
            } text: { paragraph(text) }
        case .code(_, let text):
            ScrollView(.horizontal, showsIndicators: false) {
                Text(verbatim: text).font(KFont.mono(.subheadline)).lineSpacing(4).padding(14)
            }
            .background(Color.kPanel, in: .rect(cornerRadius: 12))
            .overlay { RoundedRectangle(cornerRadius: 12).stroke(Color.kLine, lineWidth: 1) }
        case .rule:
            Rectangle().fill(Color.kLine).frame(height: 1).padding(.vertical, 8).accessibilityHidden(true)
        case .embed(let name):
            embed(name)
        case .table(let header, let rows):
            TableView(header: header, rows: rows)
        case .image(let alt, let source):
            // Never loaded by itself: opening a note must not tell a server it was read.
            if let url = URL(string: source), url.scheme != nil {
                Link(destination: url) {
                    Label { Text(verbatim: alt.isEmpty ? source : alt) } icon: { Glyph(.image, points: 17.5) }
                }
            }
        }
    }

    private func task(_ text: String, _ checked: Bool, _ level: Int) -> some View {
        row(level) {
            Checkbox(checked: checked)
        } text: {
            paragraph(text).strikethrough(checked, color: .kMuted).foregroundStyle(checked ? Color.kMuted : Color.kText)
                .multilineTextAlignment(.leading)
        }
        .accessibilityAddTraits(note == nil && checked ? .isSelected : [])
    }

    private func edit(at place: Int) {
        note?.editFrom = place
        note?.isEditing = true
    }

    @ViewBuilder private func embed(_ name: String) -> some View {
        let name = name.split(separator: "|").first.map(String.init) ?? name
        if let note, let attachment = note.attachments.first(where: { $0.name == name }) {
            AttachmentView(attachment: attachment, store: note.store, remove: note.canWrite ? { Task { await note.remove(attachment) } } : nil)
        } else {
            HStack(spacing: 10) {
                Glyph(.attach, points: 17.5).accessibilityHidden(true)
                Text(verbatim: name).font(KFont.text(.subheadline))
            }
            .foregroundStyle(Color.kMuted)
        }
    }

    private func paragraph(_ text: String) -> some View {
        Text(Inline.text(text, followed: followed)).font(KFont.text(.body)).lineSpacing(6)
    }

    @ViewBuilder private func row(_ level: Int, @ViewBuilder marker: () -> some View, @ViewBuilder text: () -> some View) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            marker().frame(minWidth: 22, alignment: .trailing).accessibilityHidden(true)
            text()
            Spacer(minLength: 0)
        }
        // A phone is narrow: past the fourth level the text would be a column of words.
        .padding(.leading, CGFloat(min(level, 4)) * 22)
    }
}

/// Where the blocks of a note are in its source.
enum BlockPlaces {
    /// The end of the first line of each block, in UTF-16 units.
    static func find(_ blocks: [MarkdownBlock], in markdown: String) -> [Int] {
        let source = markdown as NSString
        var from = 0
        return blocks.map { block in
            let text: String = switch block {
            case .heading(_, let text), .paragraph(let text), .quote(let text), .bullet(let text, _, _), .numbered(_, let text, _), .code(_, let text): text
            case .table(let header, _): header.first { !$0.isEmpty } ?? ""
            case .rule, .embed, .image: ""
            }
            // Its lines were joined, so only the start of it is sure to be in the source as it is.
            let line = text.prefix { !$0.isNewline }
            for start in [String(line.prefix(24)), String(line.prefix { $0 != " " })] where !start.isEmpty {
                let found = source.range(of: start, range: NSRange(location: from, length: source.length - from))
                guard found.location != NSNotFound else { continue }
                from = NSMaxRange(found)
                var end = 0
                source.getLineStart(nil, end: nil, contentsEnd: &end, for: found)
                return end
            }
            return from
        }
    }
}

/// Inline Markdown in Knode's type: links in ink with an indigo underline, code in Geist Mono.
enum Inline {
    static func text(_ markdown: String, followed: Set<CrossReference.Target> = []) -> AttributedString {
        var text = InlineMarkdown.render(markdown, followed: followed)
        for run in text.runs {
            if run.link != nil {
                text[run.range].foregroundColor = .kText
                text[run.range].underlineStyle = Text.LineStyle(pattern: .solid, color: .kBrand)
            }
            if let intent = run.inlinePresentationIntent {
                if intent.contains(.code) {
                    text[run.range].font = KFont.mono(.body)
                    text[run.range].backgroundColor = Color.kBrand.opacity(0.14)
                } else if intent.contains(.stronglyEmphasized) {
                    text[run.range].font = intent.contains(.emphasized) ? KFont.slanted(.bold) : KFont.text(.body, .bold)
                } else if intent.contains(.emphasized) {
                    text[run.range].font = KFont.slanted()
                }
            }
        }
        return text
    }
}

private struct Checkbox: View {
    var checked: Bool
    @ScaledMetric private var side = 18

    var body: some View {
        RoundedRectangle(cornerRadius: 3)
            .fill(checked ? Color.kBrand : .clear)
            .overlay {
                if checked {
                    Image(glyph: .done, points: (side * 0.6).rounded()).foregroundStyle(Color.kOnBrand)
                } else {
                    RoundedRectangle(cornerRadius: 3).stroke(Color.kMuted, lineWidth: 1.5)
                }
            }
            .frame(width: side, height: side)
            .alignmentGuide(.firstTextBaseline) { $0[.bottom] - 3 }
    }
}

private struct TableView: View {
    var header: [String]
    var rows: [[String]]
    @Environment(\.followedReferences) private var followed

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            Grid(alignment: .leading, horizontalSpacing: 24, verticalSpacing: 0) {
                GridRow {
                    ForEach(Array(header.enumerated()), id: \.offset) { _, cell in
                        Text(Inline.text(cell, followed: followed)).font(KFont.text(.footnote, .semibold)).foregroundStyle(Color.kMuted).padding(.vertical, 10)
                    }
                }
                ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                    Rectangle().fill(Color.kLine).frame(height: 1).gridCellUnsizedAxes(.horizontal)
                    GridRow {
                        ForEach(Array(row.enumerated()), id: \.offset) { _, cell in
                            Text(Inline.text(cell, followed: followed)).font(KFont.text(.subheadline)).padding(.vertical, 10)
                        }
                    }
                }
            }
            .padding(.horizontal, 14)
            .background(Color.kPanel, in: .rect(cornerRadius: 12))
            .overlay { RoundedRectangle(cornerRadius: 12).stroke(Color.kLine, lineWidth: 1) }
            .padding(1)
        }
        .scrollClipDisabled()
    }
}
