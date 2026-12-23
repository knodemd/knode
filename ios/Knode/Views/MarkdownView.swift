import SwiftUI

/// A Markdown body drawn as native text, block by block.
struct MarkdownView: View {
    var markdown: String
    /// The note it belongs to: its attachments are shown and its tasks can be ticked. Without one,
    /// as in an old version, it only reads.
    var note: NoteModel?

    private struct Item: Identifiable {
        var id: Int
        var block: MarkdownBlock
        /// Which task of the note it is, for its checkbox.
        var task: Int?
        var isFirst: Bool { id == 0 }
    }

    private var items: [Item] {
        var tasks = 0
        return MarkdownBlock.parse(markdown).enumerated().map { index, block in
            guard case .bullet(_, let checked?) = block else { return Item(id: index, block: block) }
            _ = checked
            defer { tasks += 1 }
            return Item(id: index, block: block, task: tasks)
        }
    }

    var body: some View {
        LazyVStack(alignment: .leading, spacing: 14) {
            ForEach(items) { item in view(item) }
        }
        .textSelection(.enabled)
    }

    @ViewBuilder private func view(_ item: Item) -> some View {
        switch item.block {
        case .heading(let level, let text):
            Text(Inline.text(text))
                .font(level == 1 ? KFont.text(.title2, .semibold) : level == 2 ? KFont.text(.title3, .semibold) : KFont.text(.body, .semibold))
                .padding(.top, item.isFirst ? 0 : level <= 2 ? 16 : 8)
                .accessibilityAddTraits(.isHeader)
        case .paragraph(let text):
            paragraph(text)
        case .quote(let text):
            paragraph(text)
                .foregroundStyle(Color.kMuted)
                .padding(.leading, 16)
                .overlay(alignment: .leading) { Rectangle().fill(Color.kIndigo).frame(width: 3) }
        case .bullet(let text, nil):
            row { Rectangle().fill(Color.kIndigo).frame(width: 5, height: 5).offset(y: -4) } text: { paragraph(text) }
        case .bullet(let text, let checked?):
            Button {
                if let task = item.task { Task { await note?.toggleTask(task) } }
            } label: {
                row {
                    Checkbox(checked: checked)
                } text: {
                    paragraph(text).strikethrough(checked, color: .kMuted).foregroundStyle(checked ? Color.kMuted : Color.kText)
                        .multilineTextAlignment(.leading)
                }
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .disabled(note == nil)
            .accessibilityAddTraits(checked ? .isSelected : [])
            .accessibilityHint(checked ? "Marks it as still to do" : "Marks it as done")
        case .numbered(let number, let text):
            row {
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
                    Label { Text(verbatim: alt.isEmpty ? source : alt) } icon: { Image(glyph: .image, points: 17.5) }
                }
            }
        }
    }

    @ViewBuilder private func embed(_ name: String) -> some View {
        let name = name.split(separator: "|").first.map(String.init) ?? name
        if let note, let attachment = note.attachments.first(where: { $0.name == name }) {
            AttachmentView(attachment: attachment, store: note.store)
        } else {
            HStack(spacing: 10) {
                Image(glyph: .attach, points: 17.5).accessibilityHidden(true)
                Text(verbatim: name).font(KFont.text(.subheadline))
            }
            .foregroundStyle(Color.kMuted)
        }
    }

    private func paragraph(_ text: String) -> some View {
        Text(Inline.text(text)).font(KFont.text(.body)).lineSpacing(6)
    }

    private func row(@ViewBuilder marker: () -> some View, @ViewBuilder text: () -> some View) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            marker().frame(width: 22, alignment: .trailing).accessibilityHidden(true)
            text()
            Spacer(minLength: 0)
        }
    }
}

/// Inline Markdown in Knode's type: links in ink with an indigo underline, code in Geist Mono.
enum Inline {
    static func text(_ markdown: String) -> AttributedString {
        var text = InlineMarkdown.render(markdown)
        for run in text.runs {
            if run.link != nil {
                text[run.range].foregroundColor = .kText
                text[run.range].underlineStyle = Text.LineStyle(pattern: .solid, color: .kIndigo)
            }
            if let intent = run.inlinePresentationIntent {
                if intent.contains(.code) {
                    text[run.range].font = KFont.mono(.body)
                    text[run.range].backgroundColor = Color.kIndigo.opacity(0.14)
                } else if intent.contains(.stronglyEmphasized) {
                    text[run.range].font = intent.contains(.emphasized) ? KFont.text(.body, .bold).italic() : KFont.text(.body, .bold)
                } else if intent.contains(.emphasized) {
                    text[run.range].font = KFont.text(.body).italic()
                }
            }
        }
        return text
    }
}

private struct Checkbox: View {
    var checked: Bool

    var body: some View {
        RoundedRectangle(cornerRadius: 3)
            .fill(checked ? Color.kIndigo : .clear)
            .overlay {
                if checked {
                    KIcon(.done, points: 10.5, color: Color(light: 0x0B0B14, dark: 0x0B0B14))
                } else {
                    RoundedRectangle(cornerRadius: 3).stroke(Color.kMuted, lineWidth: 1.5)
                }
            }
            .frame(width: 18, height: 18)
            .alignmentGuide(.firstTextBaseline) { $0[.bottom] - 3 }
    }
}

private struct TableView: View {
    var header: [String]
    var rows: [[String]]

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            Grid(alignment: .leading, horizontalSpacing: 24, verticalSpacing: 0) {
                GridRow {
                    ForEach(Array(header.enumerated()), id: \.offset) { _, cell in
                        Text(Inline.text(cell)).font(KFont.text(.footnote, .semibold)).foregroundStyle(Color.kMuted).padding(.vertical, 10)
                    }
                }
                ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                    Rectangle().fill(Color.kLine).frame(height: 1).gridCellUnsizedAxes(.horizontal)
                    GridRow {
                        ForEach(Array(row.enumerated()), id: \.offset) { _, cell in
                            Text(Inline.text(cell)).font(KFont.text(.subheadline)).padding(.vertical, 10)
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
