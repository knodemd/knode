import AppKit
import KnodeBrand
import SwiftUI

/// How the note is shown: the Markdown source, the preview, or both side by side.
enum EditorLayout: String, CaseIterable, Identifiable {
    case edit, split, preview
    var id: Self { self }

    var title: String {
        switch self {
        case .edit: String(localized: "Source")
        case .split: String(localized: "Split")
        case .preview: String(localized: "Preview")
        }
    }

    var glyph: KGlyph {
        switch self {
        case .edit: .code
        case .split: .split
        case .preview: .show
        }
    }
}

/// Which panel the inspector of the note shows.
enum InspectorPanel: Hashable {
    case links, attachments, history
}

struct NoteView: View {
    @Bindable var editor: NoteEditorModel
    @Environment(AppModel.self) private var model
    @Environment(\.kTheme) private var theme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @AppStorage("editorLayout") private var layout: EditorLayout = .split
    @AppStorage("editorSplit") private var split = 0.5
    @AppStorage(NoteWidth.key) private var width = NoteWidth.comfortable
    @AppStorage(NoteText.sizeKey) private var textSize = NoteText.standard
    @State private var isDropTargeted = false
    @State private var player = RecordingPlayer()
    /// The references of the note to notes of other spaces that lead somewhere on this Mac.
    @State private var followed: Set<CrossReference.Target> = []

    var body: some View {
        HStack(spacing: 0) {
            Group {
                if let history = model.history, let version = history.selectedVersion {
                    VersionComparisonView(history: history, version: version)
                } else {
                    editorBody
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            if let panel = inspector {
                KDivider(.vertical)
                InspectorSlot(panel: panel)
                    .frame(width: 300)
                    .transition(reduceMotion ? .opacity : .move(edge: .trailing))
            }
        }
        .animation(KMotion.animation(reduceMotion: reduceMotion), value: inspector)
        .background(theme.bg)
        .background {
            if let history = model.history {
                Color.clear.modifier(UndoConflictAlert(history: history))
            }
        }
        .onDisappear { Task { await editor.save() } }
    }

    /// The one panel shown beside the note, if any.
    private var inspector: InspectorPanel? {
        if model.isShowingAttachments, model.attachments != nil { return .attachments }
        if model.isShowingLinks, model.links != nil { return .links }
        if model.isShowingHistory, model.history != nil { return .history }
        return nil
    }

    private var editorBody: some View {
        VStack(alignment: .leading, spacing: 0) {
            header
            KDivider()
            if player.isReady {
                RecordingPlayerBar(player: player, copyLink: copyMoment)
                KDivider()
            } else if let error = player.errorMessage {
                KErrorText(error).padding(.horizontal, 28).padding(.vertical, KSpace.x2)
            }
            switch layout {
            case .edit: source
            case .preview: preview
            case .split:
                KSplit(fraction: $split) { source } trailing: { preview }
            }
        }
        .modifier(RecordingPlayback(player: player, editor: editor))
        // Files dropped on the note, outside the text, are attached and shown where it ends.
        .overlay {
            if isDropTargeted { DropHighlight() }
        }
        .onDrop(of: [.fileURL], isTargeted: $isDropTargeted) { providers in
            guard model.canAttach else { return false }
            Task { await model.attachFilesAtEnd(await DroppedItems.fileURLs(providers)) }
            return true
        }
    }

    /// A link to this moment of the audio, to paste in another note.
    private func copyMoment(_ milliseconds: Int) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString("[[\(editor.title)#\(Moment.text(milliseconds))]]", forType: .string)
    }

    private var header: some View {
        HStack(alignment: .center, spacing: KSpace.x4) {
            VStack(alignment: .leading, spacing: KSpace.x2) {
                TextField("", text: $editor.title, prompt: Text("Untitled").foregroundStyle(theme.muted), axis: .vertical)
                    .textFieldStyle(.plain)
                    .lineLimit(1...3)
                    // A title is one line, however many it takes on screen.
                    .onChange(of: editor.title) { _, title in
                        if title.contains(where: \.isNewline) { editor.title = title.split(whereSeparator: \.isNewline).joined(separator: " ") }
                    }
                    .font(KFont.ui(24, .semibold))
                    .foregroundStyle(theme.fg)
                    .accessibilityLabel("Title")
                    .disabled(model.isReadOnly)
                meta
            }
            Spacer(minLength: 0)
            ViewThatFits(in: .horizontal) {
                layoutPicker(showsTitles: true)
                layoutPicker(showsTitles: false)
            }
                .disabled(model.history?.selectedVersion != nil)
                .kTooltip(String(localized: "Source, preview, or both"))
        }
        .padding(.horizontal, 28)
        .padding(.top, KSpace.x5)
        .padding(.bottom, KSpace.x4)
    }

    /// The names of the layouts, or their icons alone where the names do not fit.
    private func layoutPicker(showsTitles: Bool) -> some View {
        KSegmented(selection: $layout, options: EditorLayout.allCases.map { KOption($0, $0.title, icon: $0.glyph) }, showsTitles: showsTitles)
            .fixedSize()
    }

    private var meta: some View {
        HStack(spacing: KSpace.x3) {
            // Said again each minute, so it does not stay at "5 seconds ago".
            TimelineView(.everyMinute) { _ in
                Text("Edited \(editor.updatedAt, format: .relative(presentation: .named))")
                    .kLineStyle(10.5)
                    .foregroundStyle(theme.muted)
            }
            if model.isReadOnly { KChip(String(localized: "Read only"), icon: .show) }
            if editor.hasUnsavedChanges {
                Text("Saving").kLineStyle(10.5).foregroundStyle(theme.muted.opacity(0.7))
            }
            if let writer = editor.otherWriter {
                WriterChip(name: writer.editorName)
                    .transition(.opacity)
            }
            if let error = editor.errorMessage ?? model.history?.errorMessage {
                HStack(spacing: 6) {
                    KIcon(.warning, size: .xs, color: theme.danger)
                    Text(error).font(KFont.ui(12)).foregroundStyle(theme.danger).lineLimit(1)
                }
            }
        }
        .animation(.easeOut(duration: KMotion.standard), value: editor.otherWriter)
    }

    private var source: some View {
        MarkdownSourceEditor(editor: editor, isReadOnly: model.isReadOnly, attachments: attachmentDrop, openWikiLink: { [model] name in
            // As in the preview: the note's attachment of that name, else the note so titled.
            if model.openAttachment(named: name) { return }
            Task { await model.openLinkedNode(titled: name) }
        })
            // Another size of text is another view: the source is styled as a whole.
            .id("\(editor.nodeID) \(textSize)")
    }

    /// Files dropped in the text and images pasted into it are attached to the note and written
    /// where they went.
    private var attachmentDrop: AttachmentDrop? {
        guard model.canAttach else { return nil }
        let model = model
        return AttachmentDrop(
            files: { await model.attachFiles($0) },
            image: { await model.attachPastedImage($0, named: $1) }
        )
    }

    /// What of a text decides which references lead somewhere, to look them up again only then.
    private static func references(in text: String) -> String {
        text.matches(of: /\[\[knode:[^|\]]*/).map { String($0.output) }.joined()
    }

    private var preview: some View {
        KScrollView {
            MarkdownPreview(markdown: editor.body, attachments: model.attachments, followed: followed)
                .task(id: "\(editor.nodeID) \(Self.references(in: editor.body))") {
                    let has = editor.body.contains("[[knode:")
                    followed = has ? Set(await model.references(of: editor.nodeID, in: editor.spaceID).map(\.target)) : []
                }
                .padding(.horizontal, 32)
                .padding(.vertical, KSpace.x6)
                .frame(maxWidth: width.points, alignment: .leading)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

/// Who else is writing the note now: an indigo chip that breathes.
private struct WriterChip: View {
    let name: String
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var dim = false

    var body: some View {
        KChip(String(localized: "\(name) is editing"), icon: .edit, kind: .accent)
            .opacity(dim ? 0.55 : 1)
            .onAppear {
                guard !reduceMotion else { return }
                withAnimation(.easeInOut(duration: 0.9).repeatForever(autoreverses: true)) { dim = true }
            }
            .accessibilityLabel("\(name) is editing this note")
    }
}

/// Two panes side by side with a line between them that drags.
struct KSplit<Leading: View, Trailing: View>: View {
    @Binding var fraction: Double
    var minimum: CGFloat = 240
    @ViewBuilder var leading: Leading
    @ViewBuilder var trailing: Trailing
    @Environment(\.kTheme) private var theme
    @State private var hovering = false
    @State private var start: Double?

    var body: some View {
        GeometryReader { geo in
            let width = geo.size.width
            let low = min(minimum / max(width, 1), 0.5), high = 1 - low
            let f = min(max(fraction, low), high)
            HStack(spacing: 0) {
                leading.frame(width: (width * f).rounded())
                Rectangle()
                    .fill(hovering || start != nil ? theme.indigo : theme.line)
                    .frame(width: 1)
                    .overlay {
                        Color.clear
                            .frame(width: 9)
                            .contentShape(Rectangle())
                            .onHover { inside in
                                hovering = inside
                                if inside { NSCursor.resizeLeftRight.push() } else { NSCursor.pop() }
                            }
                            .gesture(DragGesture(minimumDistance: 1, coordinateSpace: .global)
                                .onChanged { value in
                                    let base = start ?? f
                                    if start == nil { start = f }
                                    fraction = min(max(base + value.translation.width / width, low), high)
                                }
                                .onEnded { _ in start = nil })
                    }
                    .accessibilityHidden(true)
                trailing.frame(maxWidth: .infinity)
            }
        }
    }
}

/// The panel on the right of the note: links, attachments or history, one at a time.
private struct InspectorSlot: View {
    let panel: InspectorPanel
    @Environment(AppModel.self) private var model
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(spacing: 0) {
            HStack(alignment: .center) {
                KTabs(selection: selection, options: options, spacing: KSpace.x4)
                Spacer(minLength: KSpace.x2)
                KIconButton(.close, title: String(localized: "Close panel"), size: .small) {
                    model.isShowingAttachments = false
                    model.isShowingLinks = false
                    model.isShowingHistory = false
                }
            }
            .padding(.leading, KSpace.x4)
            .padding(.trailing, KSpace.x2)
            .padding(.top, KSpace.x3)
            KDivider()
            Group {
                switch panel {
                case .attachments:
                    if let attachments = model.attachments { NoteAttachmentsPanel(attachments: attachments) }
                case .links:
                    if let links = model.links { NoteLinksPanel(links: links) }
                case .history:
                    if let history = model.history { HistoryPanel(history: history) }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            // Lists and forms inside the panels draw on the panel, not on the system background.
            .scrollContentBackground(.hidden)
            .background(theme.panel)
        }
        .background(theme.panel)
    }

    private var options: [KOption<InspectorPanel>] {
        var options: [KOption<InspectorPanel>] = []
        if model.links != nil { options.append(KOption(.links, String(localized: "Links"), icon: .link)) }
        if model.canAttach { options.append(KOption(.attachments, String(localized: "Files"), icon: .attach)) }
        options.append(KOption(.history, String(localized: "History"), icon: .history))
        return options
    }

    private var selection: Binding<InspectorPanel> {
        Binding(get: { panel }, set: { panel in
            switch panel {
            case .links: model.isShowingLinks = true
            case .attachments: model.isShowingAttachments = true
            case .history: model.isShowingHistory = true
            }
        })
    }
}

/// Opens the audio of the note shown, when it is a recording, and plays the moment asked for.
private struct RecordingPlayback: ViewModifier {
    let player: RecordingPlayer
    let editor: NoteEditorModel
    @Environment(AppModel.self) private var model

    func body(content: Content) -> some View {
        content
            .environment(\.playMoment, play)
            .task(id: editor.nodeID) { await load() }
            .onChange(of: model.requestedMoment) { _, _ in goToRequested() }
            .onDisappear { player.close() }
    }

    private var play: (@MainActor @Sendable (Int) -> Void)? {
        guard player.isReady else { return nil }
        return { [player] moment in player.play(from: moment) }
    }

    private func load() async {
        player.close()
        guard let audio = await model.recordingAudio(of: editor.nodeID, kind: editor.kind, in: editor.spaceID) else {
            // Without audio there is no moment to go to, now or when the note is opened again.
            if model.requestedMoment?.node == editor.nodeID { model.requestedMoment = nil }
            return
        }
        await player.load(audio)
        goToRequested()
    }

    /// A link to a moment, of this note or of the one it opened.
    private func goToRequested() {
        guard let moment = model.requestedMoment, moment.node == editor.nodeID, player.isReady else { return }
        model.requestedMoment = nil
        player.seek(to: moment.milliseconds)
    }
}

/// Draws a Markdown body as it reads, in the prose of knode.md. `[[links]]` open the note they
/// name.
struct MarkdownPreview: View {
    let markdown: String
    /// The note's attachments, shown where the body says `![[name]]`.
    var attachments: NoteAttachmentsModel?
    /// The references to notes of other spaces that lead somewhere.
    var followed: Set<CrossReference.Target> = []
    @Environment(AppModel.self) private var model
    @Environment(\.kTheme) private var theme
    @Environment(\.openURL) private var openURL
    @Environment(\.playMoment) private var playMoment

    @AppStorage(NoteText.sizeKey) private var bodySize = NoteText.standard
    /// How much bigger or smaller than the standard size everything else is.
    private var scale: CGFloat { bodySize / NoteText.standard }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            ForEach(Array(MarkdownBlock.parse(markdown).enumerated()), id: \.offset) { _, block in
                view(for: block)
            }
        }
        .textSelection(.enabled)
        .tint(theme.mark)
        .environment(\.openURL, OpenURLAction { url in
            if let moment = Moment.milliseconds(of: url) {
                playMoment?(moment)
                return .handled
            }
            if let target = CrossReference.target(of: url) {
                Task { await model.openReference(target) }
                return .handled
            }
            if let title = InlineMarkdown.linkedTitle(url) {
                // `[[name]]` opens the note's attachment of that name, else the note so titled.
                if model.openAttachment(named: title) { return .handled }
                Task { await model.openLinkedNode(titled: title) }
                return .handled
            }
            return .systemAction
        })
    }

    @ViewBuilder
    private func view(for block: MarkdownBlock) -> some View {
        switch block {
        case .heading(let level, let text):
            heading(level, text)
        case .paragraph(let text):
            // In a note with audio, the time each turn starts at plays it.
            Text(prose(playMoment == nil ? text : Moment.linked(text)))
                .lineSpacing(6)
                .fixedSize(horizontal: false, vertical: true)
        case .quote(let text):
            HStack(alignment: .top, spacing: KSpace.x3) {
                Capsule().fill(theme.indigo).frame(width: 3)
                Text(prose(text, slanted: true))
                    .lineSpacing(6)
            }
            .fixedSize(horizontal: false, vertical: true)
        case .bullet(let text, let checked, let level):
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                if let checked {
                    KCheckmark(isOn: checked, side: 15)
                        .alignmentGuide(.firstTextBaseline) { $0[.bottom] - 2 }
                } else {
                    Circle().fill(theme.indigo).frame(width: 5, height: 5)
                        .alignmentGuide(.firstTextBaseline) { $0[.bottom] + 4 }
                }
                Text(prose(text, done: checked == true))
                    .lineSpacing(6)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(.leading, 6 + CGFloat(min(level, 6)) * 22)
        case .numbered(let number, let text, let level):
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Text("\(number).")
                    .font(KFont.ui(bodySize, .medium))
                    .monospacedDigit()
                    .foregroundStyle(theme.mark)
                Text(prose(text))
                    .lineSpacing(6)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(.leading, 6 + CGFloat(min(level, 6)) * 22)
        case .code(_, let text):
            ScrollView(.horizontal) {
                Text(text)
                    .font(KFont.mono(13 * scale))
                    .foregroundStyle(theme.fg)
                    .lineSpacing(4)
                    .padding(.horizontal, 18)
                    .padding(.vertical, 16)
            }
            .scrollIndicators(.never)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: KRadius.control, style: .continuous).fill(theme.panel))
            .overlay(RoundedRectangle(cornerRadius: KRadius.control, style: .continuous).strokeBorder(theme.line))
        case .rule:
            KDivider().padding(.vertical, KSpace.x2)
        case .embed(let name):
            AttachmentEmbed(name: name, attachments: attachments)
        case .table(let header, let rows):
            ScrollView(.horizontal) {
                Grid(alignment: .leading, horizontalSpacing: 0, verticalSpacing: 0) {
                    GridRow {
                        ForEach(Array(header.enumerated()), id: \.offset) { _, cell in
                            Text(prose(cell, size: 13 * scale, weight: .semibold, color: theme.fg))
                                .padding(.horizontal, KSpace.x3)
                                .padding(.vertical, KSpace.x2)
                                .frame(maxWidth: 360, alignment: .leading)
                        }
                    }
                    .background(theme.panel)
                    ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                        KDivider()
                        GridRow {
                            ForEach(Array(row.enumerated()), id: \.offset) { _, cell in
                                Text(prose(cell, size: 13 * scale))
                                    .fixedSize(horizontal: false, vertical: true)
                                    .padding(.horizontal, KSpace.x3)
                                    .padding(.vertical, KSpace.x2)
                                    .frame(maxWidth: 360, alignment: .leading)
                            }
                        }
                    }
                }
            }
            .scrollIndicators(.never)
            .clipShape(RoundedRectangle(cornerRadius: KRadius.control, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: KRadius.control, style: .continuous).strokeBorder(theme.line))
        case .image(let alt, let source):
            HStack(spacing: KSpace.x2) {
                KIcon(.image, size: .sm, color: theme.muted)
                if let url = URL(string: source), url.scheme == "https" || url.scheme == "http" {
                    Button(alt.isEmpty ? source : alt) { openURL(url) }
                        .buttonStyle(KLinkButtonStyle())
                        .font(KFont.ui(13))
                } else {
                    Text(alt.isEmpty ? source : alt).font(KFont.ui(13)).foregroundStyle(theme.muted)
                }
            }
            .kTooltip(source)
        }
    }

    @ViewBuilder
    private func heading(_ level: Int, _ text: String) -> some View {
        switch level {
        case 1:
            Text(prose(text, size: 26 * scale, weight: .bold, color: theme.fg))
                .padding(.top, KSpace.x2)
        case 2:
            Text(prose(text, size: 20 * scale, weight: .semibold, color: theme.fg))
                .padding(.top, KSpace.x3)
        case 3:
            Text(prose(text, size: 17 * scale, weight: .semibold, color: theme.fg))
                .padding(.top, KSpace.x2)
        default:
            Text(text.uppercased())
                .kLineStyle(12)
                .foregroundStyle(theme.muted)
                .padding(.top, KSpace.x2)
        }
    }

    /// Inline Markdown in the type of the preview: text a little under the
    /// foreground, bold in it, code in Geist Mono, `[[links]]` in indigo (ink with an indigo
    /// underline on paper).
    private func prose(_ text: String, size: CGFloat? = nil, weight: KFont.Weight = .regular,
                       color: Color? = nil, done: Bool = false, slanted: Bool = false) -> AttributedString {
        let size = size ?? bodySize
        var string = InlineMarkdown.render(text, followed: followed)
        let base = color ?? (done ? theme.muted.opacity(0.8) : theme.fg.opacity(0.9))
        for run in string.runs {
            let intent = run.inlinePresentationIntent ?? []
            var font = slanted ? KFont.slanted(size, weight) : KFont.ui(size, weight)
            var foreground = base
            if intent.contains(.stronglyEmphasized) {
                font = KFont.ui(size, weight == .regular ? .semibold : .bold)
                foreground = color ?? theme.fg
            }
            if intent.contains(.emphasized) { font = KFont.slanted(size, intent.contains(.stronglyEmphasized) ? (weight == .regular ? .semibold : .bold) : weight) }
            if intent.contains(.code) {
                font = KFont.mono(size * 0.88)
                foreground = theme.fg
                string[run.range].backgroundColor = theme.fg.opacity(theme.isDark ? 0.08 : 0.06)
            }
            if let link = run.link {
                font = KFont.ui(size, weight == .regular ? .medium : weight)
                if InlineMarkdown.linkedTitle(link) != nil || CrossReference.target(of: link) != nil {
                    foreground = theme.mark
                    if theme.hoverUnderline {
                        string[run.range].underlineStyle = Text.LineStyle(pattern: .solid, color: theme.indigo)
                    }
                } else {
                    foreground = theme.fg
                    string[run.range].underlineStyle = Text.LineStyle(pattern: .solid, color: theme.indigo.opacity(0.6))
                }
            }
            if done { string[run.range].strikethroughStyle = Text.LineStyle(pattern: .solid, color: theme.muted) }
            string[run.range].font = font
            string[run.range].foregroundColor = foreground
        }
        return string
    }
}

extension Author {
    /// The name shown for whoever is editing: the agent's product name when Knode knows it.
    var editorName: String {
        kind == .agent ? ConnectableAgent(agent: name)?.title ?? name : name
    }
}
