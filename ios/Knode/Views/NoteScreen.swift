import KnodeCore
import PhotosUI
import SwiftUI

/// One note, to read or to write.
struct NoteScreen: View {
    let route: NoteRoute
    @State private var note: NoteModel
    @State private var showsTags = false
    @State private var showsHistory = false
    /// The note a link for anyone is being made to.
    @State private var linking: Node?
    @State private var editor = EditorController()
    /// The title goes up to the bar once its own line has scrolled away.
    @State private var titleIsAway = false
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var phase

    init(route: NoteRoute, model: AppModel) {
        self.route = route
        _note = State(initialValue: NoteModel(route: route, app: model))
    }

    var body: some View {
        content
            // Behind the keyboard too: its corners are round.
            .background { Color.kBackground.ignoresSafeArea() }
            .navigationTitle(note.isEditing || !titleIsAway ? "" : note.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { toolbar }
            .toolbarTitleDisplayMode(.inline)
            .environment(\.openURL, OpenURLAction { url in
                if let target = CrossReference.target(of: url) {
                    Task { await note.save(); await model.follow(target) }
                    return .handled
                }
                guard let title = InlineMarkdown.linkedTitle(url) else { return .systemAction }
                Task { await note.save(); await model.follow(title: title) }
                return .handled
            })
            .task(id: model.revision) { await note.load() }
            .onAppear {
                model.openNote = note
                model.saveOpenNote = { [note] in await note.finish() }
                model.toggleEditing = { [note] in toggle(note) }
            }
            .onDisappear {
                // The next note may have taken them already.
                if model.openNote === note { model.openNote = nil; model.toggleEditing = nil }
                Task { await note.finish() }
            }
            .sheet(isPresented: $showsTags) { TagsView(note: note).errorAlert(model).knodeStyle() }
            .sheet(item: $linking) { NewLinkView(note: $0).environment(model).errorAlert(model).knodeStyle() }
            .sheet(isPresented: $showsHistory) { HistoryView(note: note).environment(model).errorAlert(model).knodeStyle() }
    }

    @ViewBuilder private var content: some View {
        if note.isMissing {
            EmptyState(glyph: .delete, title: "This note is gone", message: "It was deleted. You can bring it back from Recently Deleted.")
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if note.isEditing {
            NoteEditor(note: note, editor: editor)
        } else {
            NoteReader(note: note, titleIsAway: $titleIsAway)
                .safeAreaInset(edge: .bottom) { AddingFiles(count: note.adding) }
        }
    }

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .topBarTrailing) {
            Menu {
                Button { showsTags = true } label: { KLabel("Tags", glyph: .tag) }.disabled(note.node == nil || !note.canWrite)
                if note.canWrite {
                    Button { if let node = note.node { model.moving = NoteToMove(id: node.id, title: note.title) } } label: { KLabel("Move to Project…", glyph: .folder) }.disabled(note.node == nil)
                }
                Button { showsHistory = true } label: { KLabel("History", glyph: .history) }.disabled(note.node == nil)
                Button { UIPasteboard.general.string = "[[\(note.title)]]" } label: { KLabel("Copy Link", glyph: .link) }
                ShareLink(item: "# \(note.title)\n\n\(note.body)", preview: SharePreview(note.title)) { KLabel("Share Text", glyph: .export) }
                if model.sync.isShared(model.space.id), let node = note.node {
                    Button { linking = node } label: { KLabel("Make a link for anyone…", glyph: .show) }
                }
                if note.canWrite {
                    Divider()
                    Button(role: .destructive) { delete() } label: { KLabel("Delete", glyph: .delete) }.tint(.red).disabled(note.node == nil)
                }
            } label: { Image(glyph: .more) }
                .accessibilityLabel("More")
                .accessibilityIdentifier("note-menu")
                .disabled(note.isMissing)
        }
        ToolbarSpacer(.fixed, placement: .topBarTrailing)
        ToolbarItem(placement: .topBarTrailing) {
            if note.isEditing {
                Button { toggle(note) } label: { Text("Done").font(KFont.text(.body, .semibold)) }
                    .accessibilityIdentifier("done")
            } else if note.canWrite {
                Button { toggle(note) } label: { Image(glyph: .edit) }
                    .accessibilityLabel("Edit")
                    .accessibilityIdentifier("edit")
                    .disabled(note.isMissing)
            }
        }
    }

    private func toggle(_ note: NoteModel) {
        if note.isEditing {
            note.place = editor.place
            note.returning = editor.place
            editor.endEditing()
            note.isEditing = false
            Task { await note.finish() }
        } else if note.canWrite {
            note.isEditing = true
        } else {
            model.sayReadOnly()
        }
    }

    private func delete() {
        guard let node = note.node else { return }
        Task {
            await note.finish()
            await model.delete(node.id, title: note.title)
        }
    }
}

/// The note as it reads.
struct NoteReader: View {
    var note: NoteModel
    @Binding var titleIsAway: Bool
    @State private var position = ScrollPosition()
    /// Where the editor was left, until the text is there to scroll.
    @State private var returning: Double?
    @Environment(AppModel.self) private var model

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                Text(note.title)
                    .font(KFont.text(.title, .semibold))
                    .tracking(-0.4)
                    .textSelection(.enabled)
                    .accessibilityAddTraits(.isHeader)
                if let node = note.node { details(node).padding(.top, 12) }
                MarkdownView(markdown: note.body, note: note)
                    .environment(\.followedReferences, Set(note.followed.keys))
                    .padding(.top, 24)
                if note.body.isEmpty, note.looseAttachments.isEmpty, note.canWrite {
                    Button("Write something…") { note.isEditing = true }.buttonStyle(.plain).foregroundStyle(Color.kMuted)
                }
                if !note.looseAttachments.isEmpty {
                    VStack(alignment: .leading, spacing: 12) {
                        Text("Attachments").kLabel().foregroundStyle(Color.kMuted)
                        ForEach(note.looseAttachments) { file in
                            AttachmentView(attachment: file, store: note.store, remove: note.canWrite ? { Task { await note.remove(file) } } : nil)
                        }
                    }
                    .padding(.top, 32)
                }
                LinksSection(links: note.links).padding(.top, 36)
            }
            .frame(maxWidth: 680, alignment: .leading)
            .padding(.horizontal, 20)
            .padding(.top, 8)
            .padding(.bottom, 60)
            .frame(maxWidth: .infinity)
        }
        .scrollPosition($position)
        .onScrollGeometryChange(for: ScrollGeometry.self) { $0 } action: { _, now in
            let length = now.contentSize.height - now.containerSize.height + now.contentInsets.top + now.contentInsets.bottom
            if let place = returning, length > 1 {
                returning = nil
                let wanted = place * now.contentSize.height - now.containerSize.height / 3
                // Never past the ends: a scroll that cannot get where it is sent never ends.
                if wanted >= length - now.contentInsets.top { position.scrollTo(edge: .bottom) } else if wanted > 0 { position.scrollTo(y: wanted) }
            }
            note.place = length > 1 ? min(max((now.contentOffset.y + now.contentInsets.top) / now.contentSize.height, 0), 1) : nil
        }
        .onAppear {
            // Only after Done: coming Back from a link, the reader is where it was.
            returning = note.returning
            note.returning = nil
        }
        .onScrollGeometryChange(for: Bool.self) { $0.contentOffset.y + $0.contentInsets.top > 48 } action: { _, away in titleIsAway = away }
        .accessibilityIdentifier("reader")
    }

    private func details(_ node: Node) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                if node.kind != NodeKind.note { Glyph(.kind(node.kind), points: 14, beside: .subheadline).accessibilityHidden(true) }
                Text(LastChange.text(of: node, author: note.author))
            }
            .kMeta(.subheadline)
            if !node.tags.isEmpty {
                // Each takes a touch 44 points tall, whatever it looks like.
                FlowLayout(spacing: 8, lineSpacing: 0) {
                    ForEach(node.tags, id: \.self) { tag in
                        Button { model.section = .tag(tag); model.route = nil } label: {
                            Text(verbatim: "#\(tag)").font(KFont.text(.footnote, .medium))
                                .padding(.horizontal, 12).padding(.vertical, 7)
                                .background(Color.kHighlight, in: .capsule)
                                .frame(minHeight: 44)
                                .contentShape(.rect)
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(.vertical, -6)
            }
        }
    }
}

/// Who changed a note last, and when.
enum LastChange {
    static func text(of node: Node, author: ChangeAuthor?, now: Date = .now) -> String {
        // The clock of another device may be ahead of this one.
        let when = min(Date(unixMilliseconds: node.updatedAt), now)
        // In the middle of the sentence.
        let ago = now.timeIntervalSince(when) < 60 ? String(localized: "just now", comment: "In the middle of a sentence: changed just now by you")
            : { $0.prefix(1).lowercased() + $0.dropFirst() }(when.ago)
        if let author, !author.you {
            let name = author.name.isEmpty ? String(localized: "someone in the space") : author.name
            return node.updatedBy.kind == .agent ? String(localized: "Changed \(ago) by \(node.updatedBy.actor), of \(name)") : String(localized: "Changed \(ago) by \(name)")
        }
        let isYou = node.updatedBy.kind == .person && (author?.you ?? node.updatedBy.isUnnamed)
        return isYou ? String(localized: "Changed \(ago) by you") : String(localized: "Changed \(ago) by \(node.updatedBy.actor)")
    }
}

/// The notes this one links to and those that link to it.
private struct LinksSection: View {
    var links: [NodeLink]

    var body: some View {
        VStack(alignment: .leading, spacing: 24) {
            group("Linked from", links.filter { !$0.outgoing })
            group("Links to", links.filter(\.outgoing))
        }
    }

    @ViewBuilder private func group(_ title: LocalizedStringKey, _ links: [NodeLink]) -> some View {
        if !links.isEmpty {
            VStack(alignment: .leading, spacing: 0) {
                Text(title).kLabel().foregroundStyle(Color.kMuted).padding(.bottom, 6).accessibilityAddTraits(.isHeader)
                ForEach(links) { link in LinkRow(link: link) }
            }
        }
    }
}

private struct LinkRow: View {
    @Environment(AppModel.self) private var model
    var link: NodeLink

    var body: some View {
        Button { model.path.append(.note(link.node)) } label: {
            HStack(spacing: 12) {
                Glyph(.connect, points: 17.5).foregroundStyle(Color.kBrand).accessibilityHidden(true)
                Text(link.title).font(KFont.text(.callout, .medium)).multilineTextAlignment(.leading)
                Spacer(minLength: 8)
                if link.kind != "mentions" { Text(CoreText.link(link.label)).kMeta() }
                Glyph(.forward, points: 12).foregroundStyle(Color.kMuted).accessibilityHidden(true)
            }
            .frame(minHeight: 48)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .overlay(alignment: .bottom) { Rectangle().fill(Color.kLine).frame(height: 0.5) }
    }
}

/// Lays its children out in lines, like words.
struct FlowLayout: Layout {
    var spacing: CGFloat = 8
    var lineSpacing: CGFloat?

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        place(in: proposal.width ?? .infinity, subviews).size
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let placed = place(in: bounds.width, subviews)
        for (subview, origin) in zip(subviews, placed.origins) {
            subview.place(at: CGPoint(x: bounds.minX + origin.x, y: bounds.minY + origin.y), proposal: .init(width: bounds.width, height: nil))
        }
    }

    private func place(in width: CGFloat, _ subviews: Subviews) -> (size: CGSize, origins: [CGPoint]) {
        var origins: [CGPoint] = []
        var x: CGFloat = 0, y: CGFloat = 0, line: CGFloat = 0, widest: CGFloat = 0
        for subview in subviews {
            let size = subview.sizeThatFits(.init(width: width, height: nil))
            if x > 0, x + size.width > width { x = 0; y += line + (lineSpacing ?? spacing); line = 0 }
            origins.append(CGPoint(x: x, y: y))
            x += size.width + spacing
            widest = max(widest, x - spacing)
            line = max(line, size.height)
        }
        return (CGSize(width: widest, height: y + line), origins)
    }
}

/// The tags of a note.
struct TagsView: View {
    var note: NoteModel
    @Environment(\.dismiss) private var dismiss
    @State private var tags: [String] = []
    @State private var typed = ""
    @State private var used: [TagCount] = []
    @FocusState private var focused: Bool

    var body: some View {
        NavigationStack {
            KForm {
                Section {
                    HStack {
                        TextField("Add a tag", text: $typed)
                            .textInputAutocapitalization(.never).autocorrectionDisabled()
                            .focused($focused).submitLabel(.done).onSubmit(add)
                            .accessibilityIdentifier("tag-field")
                        Button("Add", action: add).disabled(clean(typed).isEmpty)
                    }
                    ForEach(tags, id: \.self) { tag in
                        Label { Text(tag) } icon: { Glyph(.tag, points: 17.5) }
                    }
                    .onDelete { tags.remove(atOffsets: $0) }
                }
                let more = used.filter { !tags.contains($0.tag) && (typed.isEmpty || $0.tag.hasPrefix(clean(typed))) }
                if !more.isEmpty {
                    Section("In this space") {
                        ForEach(more) { tag in
                            Button { tags.append(tag.tag); typed = "" } label: {
                                Label { Text(tag.tag) } icon: { Glyph(.add, points: 14) }
                            }
                        }
                    }
                }
            }
            .navigationTitle("Tags")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save") {
                        add()
                        Task { await note.setTags(tags); dismiss() }
                    }
                }
            }
        }
        .presentationDetents([.medium, .large])
        .presentationBackground(Color.kBackground)
        .task {
            tags = note.node?.tags ?? []
            used = (try? await note.store.tags()) ?? []
            focused = tags.isEmpty
        }
    }

    /// A tag is one word: spaces become hyphens.
    private func clean(_ text: String) -> String {
        String(text.lowercased().split { $0.isWhitespace || $0 == "#" }.joined(separator: "-").prefix(64))
    }

    private func add() {
        let tag = clean(typed)
        if !tag.isEmpty, !tags.contains(tag) { tags.append(tag) }
        typed = ""
    }
}

/// Every version of a note, with who wrote it and when.
struct HistoryView: View {
    var note: NoteModel
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var versions: [NoteVersion]?
    @State private var authors: [Int64: ChangeAuthor] = [:]

    var body: some View {
        NavigationStack {
            List(versions ?? []) { version in
                NavigationLink {
                    VersionView(version: version, canRestore: note.canWrite && version.seq != versions?.first?.seq) {
                        await note.restore(version)
                        dismiss()
                    }
                } label: {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(verb(version)).font(KFont.text(.body, .medium))
                        Text(Date(unixMilliseconds: version.changedAt), format: .dateTime.day().month().hour().minute())
                            .kMeta()
                    }
                    .padding(.vertical, 2)
                }
                .listRowBackground(Color.clear)
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(Color.kBackground)
            .overlay { if versions == nil { ProgressView() } }
            .navigationTitle("History")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } } }
        }
        .task {
            do { (versions, authors) = try await note.history() } catch { model.show(error); dismiss() }
        }
    }

    private func verb(_ version: NoteVersion) -> String {
        let author = version.changeId.flatMap { authors[$0] }
        if version.changedBy.kind == .person, author?.you ?? version.changedBy.isUnnamed {
            if version.restoredFrom != nil { return String(localized: "You brought back an earlier version") }
            return switch version.op {
            case .create: String(localized: "You wrote it")
            case .update: String(localized: "You changed it")
            case .delete: String(localized: "You deleted it")
            }
        }
        let who = Self.name(version.changedBy, author)
        if version.restoredFrom != nil { return String(localized: "\(who) brought back an earlier version") }
        return switch version.op {
        case .create: String(localized: "\(who) wrote it")
        case .update: String(localized: "\(who) changed it")
        case .delete: String(localized: "\(who) deleted it")
        }
    }

    /// Other people by the name of their account: what a change calls its author is only what that
    /// device wrote.
    private static func name(_ by: Provenance, _ author: ChangeAuthor?) -> String {
        guard let author, !author.you else { return by.actor }
        let name = author.name.isEmpty ? String(localized: "Someone in the space") : author.name
        return by.kind == .agent ? String(localized: "\(by.actor), of \(name),") : name
    }
}

private struct VersionView: View {
    var version: NoteVersion
    var canRestore: Bool
    var restore: () async -> Void

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                Text(version.title).font(KFont.text(.title2, .semibold))
                MarkdownView(markdown: version.body, note: nil)
            }
            .frame(maxWidth: 680, alignment: .leading)
            .padding(20)
            .frame(maxWidth: .infinity)
        }
        .navigationTitle(Date(unixMilliseconds: version.changedAt).formatted(.dateTime.day().month().hour().minute()))
        .toolbar {
            if canRestore, version.op != .delete {
                ToolbarItem(placement: .confirmationAction) { Button("Bring Back") { Task { await restore() } } }
            }
        }
    }
}
