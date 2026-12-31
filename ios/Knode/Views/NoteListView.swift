import KnodeCore
import SwiftUI

/// The notes of a section, or the results of a search in the whole space.
struct NoteListView: View {
    /// Off while the sidebar, which has the same menu, is beside it.
    var showsSpaces = true
    @Environment(AppModel.self) private var model
    @Environment(\.horizontalSizeClass) private var width
    @Environment(\.dynamicTypeSize) private var size
    @State private var rows: [NoteRow] = []
    @State private var deleted: [DeletedNote] = []
    @State private var search = NoteSearch()
    @State private var loaded = false
    /// The space has more notes here than a list reads.
    @State private var isFull = false
    /// How many recent notes show; the end of the list asks for more.
    @State private var limit: UInt32 = 200
    @FocusState private var searching: Bool

    private struct LoadKey: Equatable {
        var section: ListSection?
        var revision: Int
        var space: String
        var limit: UInt32
    }

    private struct SearchKey: Equatable {
        var query: String
        var revision: Int
        var attempt: Int
    }

    /// How many times the person asked to search again after a search that failed.
    @State private var attempt = 0

    private var query: String { model.query.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        @Bindable var model = model
        list
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.large)
            .searchable(text: $model.query, isPresented: $model.isSearching, prompt: Text("Search"))
            .toolbar { toolbar }
            .task(id: LoadKey(section: model.section, revision: model.revision, space: model.space.id, limit: limit)) { await load() }
            .task(id: SearchKey(query: query, revision: model.revision, attempt: attempt)) {
                await search.run(query) { early in
                    let found = try await model.meaning.search(query, in: model.store, early: early)
                    return (found.hits, model.meaning.isReady ? found.waiting : 0)
                }
            }
            .onChange(of: model.section) { isFull = false; limit = 200; loaded = false; rows = []; deleted = [] }
    }

    @ViewBuilder private var list: some View {
        @Bindable var model = model
        List(selection: $model.route) {
            SpaceNotice().listRowSeparator(.hidden).listRowBackground(Color.clear)
            if !query.isEmpty {
                if search.waiting > 0 {
                    Text("\(Int(search.waiting)) notes are still being indexed. Until then they are found by their words.")
                        .kMeta()
                        .listRowSeparator(.hidden)
                        .listRowBackground(Color.clear)
                        .accessibilityIdentifier("still-indexing")
                }
                ForEach(search.hits, id: \.node.id) { hit in
                    NoteRowView(row: NoteRow(node: hit.node, excerpt: hit.snippet), query: query)
                        .noteActions(id: hit.node.id, title: hit.node.title)
                }
            } else if model.section == .deleted {
                ForEach(deleted) { note in DeletedRow(note: note) }
            } else if model.section == .recent {
                ForEach(groups, id: \.title) { group in
                    Section {
                        ForEach(group.rows) { note($0) }
                    } header: { Text(group.title).kLabel().foregroundStyle(Color.kMuted) }
                }
                more
            } else {
                ForEach(rows) { note($0) }
                more
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(Color.kBackground)
        .scrollDismissesKeyboard(.immediately)
        .overlay { empty }
        .refreshable { await load(); await model.refresh() }
        .accessibilityIdentifier("notes")
    }

    private func note(_ row: NoteRow) -> some View {
        NoteRowView(row: row).noteActions(id: row.node.id, title: row.node.title)
    }

    @ViewBuilder private var more: some View {
        if model.section == .recent || model.section == .all, rows.count == Int(limit), limit < SpaceStore.listLimit {
            ProgressView()
                .frame(maxWidth: .infinity)
                .listRowSeparator(.hidden)
                .listRowBackground(Color.clear)
                .onAppear { limit = min(limit + 300, SpaceStore.listLimit) }
        } else if isFull {
            Text("These are the newest \(Int(SpaceStore.listLimit)). Search finds the others.")
                .kMeta()
                .frame(maxWidth: .infinity)
                .multilineTextAlignment(.center)
                .listRowSeparator(.hidden)
                .listRowBackground(Color.clear)
        }
    }

    @ViewBuilder private var empty: some View {
        if !query.isEmpty {
            switch search.state(of: query) {
            case .found: EmptyView()
            case .nothing:
                ContentUnavailableView {
                    Label { Text("No results for “\(query)”").lineLimit(3) } icon: { Glyph(.search, points: 42).foregroundStyle(Color.kBrand) }
                        .font(KFont.text(.title3, .semibold))
                } description: {
                    // With the largest text there is room over the keyboard only for the button.
                    if !size.isAccessibilitySize || !model.canWrite { Text("Check the spelling or try other words.").font(KFont.text(.subheadline)) }
                } actions: {
                    // Only where the person can write.
                    if model.canWrite {
                        Button { model.newNote(title: query) } label: {
                            Text("Create note “\(query)”").lineLimit(2).frame(minHeight: 34)
                        }
                        .buttonStyle(.glass)
                    }
                }
            case .searching: Searching()
            case .failed:
                VStack(spacing: 20) {
                    EmptyState(glyph: .warning, title: "The search did not work", message: "Your notes are safe. Try it again in a moment.")
                    Button("Try Again") { attempt += 1 }.buttonStyle(.glass)
                }
            }
        } else if loaded, rows.isEmpty, deleted.isEmpty {
            switch model.section {
            case .deleted:
                EmptyState(glyph: .delete, title: "Nothing deleted", message: "Notes you delete wait here, and you can bring them back.")
            case .project:
                EmptyState(glyph: .folder, title: "No notes yet", message: "Notes you write here become part of this project.")
            default:
                if !model.canWrite {
                    EmptyState(glyph: .note, title: "Nothing here yet", message: "What the people of this space write shows here.")
                } else { EmptyState(glyph: .knode, title: "Your memory starts here", message: "Write a note, record a thought, or save something from another app with Share.") }
            }
        }
    }

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        // The letters of the title are wide: one that does not fit gets smaller before it is cut.
        ToolbarItem(placement: .largeTitle) {
            title.font(KFont.display(30)).foregroundStyle(Color.kText)
                .lineLimit(1).minimumScaleFactor(0.6).fixedSize(horizontal: false, vertical: true)
                .padding(.top, 12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityAddTraits(.isHeader)
        }
        if showsSpaces { ToolbarItem(placement: width == .compact ? .topBarTrailing : .topBarLeading) { SpaceMenu() } }
        if width == .compact {
            DefaultToolbarItem(kind: .search, placement: .bottomBar)
            ToolbarSpacer(.fixed, placement: .bottomBar)
            ToolbarItem(placement: .bottomBar) { record }
            ToolbarItem(placement: .bottomBar) { compose }
        } else {
            ToolbarItem(placement: .topBarTrailing) { record }
            ToolbarItem(placement: .topBarTrailing) { compose }
        }
    }

    private var record: some View {
        Button { model.sheet = .record } label: { Image(glyph: .microphone) }
            .accessibilityLabel("Record")
            .accessibilityIdentifier("record")
    }

    private var compose: some View {
        Button { model.newNote() } label: { Image(glyph: .edit) }
            .opacity(model.canWrite ? 1 : 0.4)
            .accessibilityLabel("New Note")
            .accessibilityIdentifier("new-note")
    }

    private var title: Text {
        switch model.section ?? .recent {
        case .recent: Text("Recent")
        case .all: Text("All Notes")
        case .deleted: Text("Recently Deleted")
        case .project(_, let title): Text(verbatim: title)
        case .tag(let tag): Text(verbatim: "#\(tag)")
        }
    }

    private var groups: [(title: String, rows: [NoteRow])] { DayGroups.group(rows) }

    private func load() async {
        do {
            var found: [NoteRow] = []
            var gone: [DeletedNote] = []
            switch model.section ?? .recent {
            case .recent, .all: found = try await model.store.recent(limit: limit)
            case .project(let id, _): found = try await model.store.notes(ofProject: id)
            case .tag(let tag): found = try await model.store.notes(tagged: tag)
            case .deleted: gone = try await model.store.deleted()
            }
            // A slow read of the space or the section left behind is not shown in this one.
            guard !Task.isCancelled else { return }
            rows = found
            deleted = gone
            isFull = found.count == Int(SpaceStore.listLimit)
            loaded = true
        } catch { model.show(error) }
    }
}

/// What a search found, and whether that is already the answer.
@MainActor
@Observable
final class NoteSearch {
    enum State { case searching, found, nothing, failed }

    private(set) var hits: [SearchHit] = []
    /// The notes this search found by their words only, while they wait to be indexed.
    private(set) var waiting: UInt64 = 0
    /// The words of the last search that ended, and whether it failed.
    private var ended: (query: String, failed: Bool)?

    func state(of query: String) -> State {
        if !hits.isEmpty { return .found }
        guard let ended, ended.query == query else { return .searching }
        return ended.failed ? .failed : .nothing
    }

    /// Runs in a task that is cancelled by the next letter. `search` may tell what it finds first.
    func run(_ query: String, _ search: @MainActor (_ early: @MainActor (MeaningResults) -> Void) async throws -> (hits: [SearchHit], waiting: UInt64)) async {
        guard !query.isEmpty else { hits = []; waiting = 0; ended = nil; return }
        // A letter that is followed by another is not worth a search.
        try? await Task.sleep(for: .milliseconds(80))
        guard !Task.isCancelled else { return }
        do {
            let found = try await search { early in if !Task.isCancelled { hits = early.hits } }
            guard !Task.isCancelled else { return }
            (hits, waiting) = found
            ended = (query, false)
        } catch {
            guard !Task.isCancelled else { return }
            (hits, waiting) = ([], 0)
            ended = (query, true)
        }
    }
}

/// Shown only when a search takes long enough to wonder: most end sooner.
private struct Searching: View {
    @State private var isLong = false

    var body: some View {
        ProgressView("Searching…")
            .foregroundStyle(Color.kMuted)
            .opacity(isLong ? 1 : 0)
            .task { try? await Task.sleep(for: .milliseconds(400)); isLong = !Task.isCancelled }
    }
}

/// Recent notes by day, the way people look back: today, yesterday, this week, then by month.
enum DayGroups {
    static func group(_ rows: [NoteRow], now: Date = .now, calendar: Calendar = .current) -> [(title: String, rows: [NoteRow])] {
        var out: [(title: String, rows: [NoteRow])] = []
        for row in rows {
            let title = title(for: Date(unixMilliseconds: row.node.updatedAt), now: now, calendar: calendar)
            if out.last?.title == title { out[out.count - 1].rows.append(row) } else { out.append((title, [row])) }
        }
        return out
    }

    private static func title(for date: Date, now: Date, calendar: Calendar) -> String {
        let days = calendar.dateComponents([.day], from: calendar.startOfDay(for: date), to: calendar.startOfDay(for: now)).day ?? 0
        if days <= 0 { return String(localized: "Today") }
        if days == 1 { return String(localized: "Yesterday") }
        if days < 7 { return String(localized: "Previous 7 days") }
        let sameYear = calendar.isDate(date, equalTo: now, toGranularity: .year)
        return date.formatted(sameYear ? .dateTime.month(.wide) : .dateTime.month(.wide).year())
    }
}

struct EmptyState: View {
    var glyph: KGlyph
    var title: LocalizedStringKey
    var message: LocalizedStringKey

    var body: some View {
        VStack(spacing: 12) {
            Glyph(glyph, points: 42).foregroundStyle(Color.kBrand).accessibilityHidden(true)
            Text(title).font(KFont.text(.title3, .semibold))
            Text(message).font(KFont.text(.subheadline)).foregroundStyle(Color.kMuted).multilineTextAlignment(.center)
        }
        .padding(.horizontal, 40)
        .frame(maxWidth: 420)
    }
}

/// A note in a list: its title and when it changed, then the start of its text, after the name of the
/// agent that wrote it, if one did.
struct NoteRowView: View {
    var row: NoteRow
    /// The words looked for, to mark them.
    var query = ""
    @Environment(AppModel.self) private var model
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        NavigationLink(value: NoteRoute.note(row.node.id)) {
            VStack(alignment: .leading, spacing: 2) {
                if size.isAccessibilitySize {
                    title
                    time
                } else {
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        title
                        Spacer(minLength: 0)
                        time
                    }
                }
                if !excerpt.characters.isEmpty {
                    Text(excerpt).font(KFont.text(.subheadline)).foregroundStyle(Color.kMuted).lineLimit(size.isAccessibilitySize ? 4 : 2)
                }
            }
        }
        .navigationLinkIndicatorVisibility(.hidden)
        .listRowInsets(.vertical, 9)
        .alignmentGuide(.listRowSeparatorLeading) { _ in 0 }
        .listRowBackground(model.route == .note(row.node.id) ? Color.kHighlight : .clear)
        .listRowSeparatorTint(Color.kLine)
        .accessibilityElement(children: .combine)
    }

    private var title: some View {
        HStack(alignment: .firstTextBaseline, spacing: 7) {
            // A plain note needs no icon to say so.
            if row.node.kind != NodeKind.note {
                Glyph(.kind(row.node.kind), points: 14).foregroundStyle(Color.kMuted).alignmentGuide(.firstTextBaseline) { $0[.bottom] - 1 }.accessibilityHidden(true)
            }
            Text(row.node.title).font(KFont.text(.body, .semibold)).lineLimit(size.isAccessibilitySize ? nil : 1)
        }
    }

    private var time: some View {
        Text(Date(unixMilliseconds: row.node.updatedAt).ago).kMeta().lineLimit(1).fixedSize()
    }

    private var excerpt: AttributedString {
        let text = Excerpt.attributed(row.excerpt, query: query)
        guard row.node.updatedBy.kind == .agent else { return text }
        var by = AttributedString(row.node.updatedBy.actor)
        by.font = KFont.text(.subheadline, .medium)
        by.foregroundColor = .kText
        return text.characters.isEmpty ? by : by + AttributedString("  ") + text
    }
}

enum Excerpt {
    /// The start of a note without the brackets of its links; in a search, the snippet of the core
    /// with the words it found in bold.
    static func attributed(_ text: String, query: String) -> AttributedString {
        let plain = text
            .replacing(/!?\[\[([^\]|]*\|)?([^\]]*)\]\]/) { String($0.output.2) }
            .replacing(/\[([^\]]*)\]\([^)]*\)/) { String($0.output.1) }
            .replacing(/\s+/, with: " ")
        guard !query.isEmpty else { return AttributedString(plain) }
        var out = AttributedString()
        for (index, part) in plain.components(separatedBy: "**").enumerated() {
            var piece = AttributedString(part)
            if !index.isMultiple(of: 2) {
                piece.font = KFont.text(.subheadline, .semibold)
                piece.foregroundColor = .kText
                piece.backgroundColor = Color.kBrand.opacity(0.28)
            }
            out += piece
        }
        return out
    }
}

struct DeletedRow: View {
    @Environment(AppModel.self) private var model
    var note: DeletedNote
    @Environment(\.dynamicTypeSize) private var size
    @State private var reads = false
    @State private var erases = false

    var body: some View {
        let layout = size.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading, spacing: 10)) : AnyLayout(HStackLayout())
        layout {
            VStack(alignment: .leading, spacing: 4) {
                Text(note.title.isEmpty ? String(localized: "Untitled") : note.title).font(KFont.text(.body, .semibold)).lineLimit(2)
                if let until = note.until {
                    Text("Erased on another device. Your copy is here until \(Date(unixMilliseconds: until).formatted(date: .abbreviated, time: .omitted)).").kMeta()
                } else {
                    Text(Date(unixMilliseconds: note.deletedAt).ago).kMeta()
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(.rect)
            .onTapGesture { reads = true }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isButton)
            if model.canWrite {
                Button("Bring Back") { Task { await model.bringBack(note) } }
                    .buttonStyle(RowButtonStyle())
            }
        }
        .listRowBackground(Color.clear)
        .listRowSeparatorTint(Color.kLine)
        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
            if note.mayErase {
                Button { erases = true } label: { KLabel("Erase for good", glyph: .delete) }.tint(Color.kDanger)
            }
        }
        .erasing(note, isPresented: $erases) {}
        .sheet(isPresented: $reads) { DeletedNoteView(note: note).environment(model).knodeStyle() }
    }
}

/// The button of a row: its touch is 44 points tall, more than it looks.
private struct RowButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(KFont.text(.subheadline, .semibold))
            .foregroundStyle(Color.kText)
            .lineLimit(1)
            .padding(.horizontal, 12).padding(.vertical, 7)
            .background(Color.kHighlight.opacity(configuration.isPressed ? 0.6 : 1), in: .capsule)
            .frame(minHeight: 44)
            .contentShape(.rect)
    }
}

/// The text a deleted note had, to read before bringing it back.
struct DeletedNoteView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var note: DeletedNote
    @State private var text: String?
    @State private var erases = false

    var body: some View {
        NavigationStack {
            ScrollView {
                if let text {
                    Group {
                        if text.isEmpty { Text("This note has no text.").foregroundStyle(Color.kMuted) } else { MarkdownView(markdown: text) }
                    }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(20)
                }
            }
            .background(Color.kBackground)
            .navigationTitle(note.title.isEmpty ? String(localized: "Untitled") : note.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } }
                if model.canWrite {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Bring Back") { Task { await model.bringBack(note); dismiss() } }
                    }
                }
                if note.mayErase {
                    ToolbarItem(placement: .bottomBar) {
                        Button("Erase for good", role: .destructive) { erases = true }.tint(Color.kDanger)
                    }
                }
            }
            .erasing(note, isPresented: $erases) { dismiss() }
        }
        .task {
            do { text = try await model.store.history(of: note.id).first { $0.seq == note.version }?.body ?? "" } catch { model.show(error); dismiss() }
        }
    }
}

private struct ErasingNote: ViewModifier {
    @Environment(AppModel.self) private var model
    var note: DeletedNote
    @Binding var isPresented: Bool
    var done: () -> Void

    /// A space the person is out of, or that was deleted, reaches no other device.
    private var syncs: Bool {
        switch model.sync.status(of: model.space.id) {
        case .localOnly, .over: false
        default: true
        }
    }

    func body(content: Content) -> some View {
        content.confirmationDialog("Erase “\(note.title.isEmpty ? String(localized: "Untitled") : note.title)” for good?", isPresented: $isPresented, titleVisibility: .visible) {
            Button("Erase for good", role: .destructive) { Task { await model.erase(note); done() } }
        } message: {
            // The copy of a note erased on another device is only here.
            if syncs, note.until == nil {
                Text("Its text, its earlier versions and its files go from this device now. On your other devices, and on those of the people in this space, it moves to Recently Deleted for 30 days. An encrypted copy stays on the server or in the shared folder: whoever is in this space, also someone you invite later, could recover it with other software. This can't be undone.")
            } else {
                Text("Its text, its earlier versions and its files go from this device now. This can't be undone.")
            }
        }
    }
}

extension View {
    /// Asks before erasing a deleted note for good, and says what it does on the other devices.
    func erasing(_ note: DeletedNote, isPresented: Binding<Bool>, done: @escaping () -> Void) -> some View {
        modifier(ErasingNote(note: note, isPresented: isPresented, done: done))
    }

    /// What a note in a list answers to: a swipe or a long press.
    func noteActions(id: Node.ID, title: String) -> some View { modifier(NoteActions(id: id, title: title)) }
}

private struct NoteActions: ViewModifier {
    @Environment(AppModel.self) private var model
    var id: Node.ID
    var title: String

    func body(content: Content) -> some View {
        content
            .swipeActions(edge: .trailing) {
                if model.canWrite {
                    Button(role: .destructive) { delete() } label: { KLabel("Delete", glyph: .delete) }
                        .tint(Color.kDanger)
                }
            }
            .contextMenu {
                Button { model.openNote(id) } label: { KLabel("Open", glyph: .note) }
                Button { UIPasteboard.general.string = "[[\(title)]]" } label: { KLabel("Copy Link", glyph: .link) }
                if model.canWrite {
                    Button { model.moving = NoteToMove(id: id, title: title) } label: { KLabel("Move to Project…", glyph: .folder) }
                    Divider()
                    Button(role: .destructive) { delete() } label: { KLabel("Delete", glyph: .delete) }.tint(.red)
                }
            }
    }

    private func delete() { Task { await model.delete(id, title: title) } }
}
