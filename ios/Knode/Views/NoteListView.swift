import KnodeCore
import SwiftUI

/// The notes of a section, or the results of a search in the whole space.
struct NoteListView: View {
    /// Off while the sidebar, which has the same menu, is next to it.
    var showsSpaces = true
    @Environment(AppModel.self) private var model
    @Environment(\.horizontalSizeClass) private var width
    @State private var rows: [NoteRow] = []
    @State private var deleted: [DeletedNote] = []
    @State private var hits: [SearchHit] = []
    @State private var loaded = false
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
    }

    private var query: String { model.query.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        @Bindable var model = model
        list
            .navigationTitle(title)
            .navigationSubtitle(model.space.name)
            .navigationBarTitleDisplayMode(.large)
            .searchable(text: $model.query, isPresented: $model.isSearching, prompt: Text("Search"))
            .toolbar { toolbar }
            .task(id: LoadKey(section: model.section, revision: model.revision, space: model.space.id, limit: limit)) { await load() }
            .task(id: SearchKey(query: query, revision: model.revision)) { await search() }
            .onChange(of: model.section) { limit = 200; loaded = false; rows = []; deleted = [] }
    }

    @ViewBuilder private var list: some View {
        @Bindable var model = model
        List(selection: $model.route) {
            if !query.isEmpty {
                ForEach(hits, id: \.node.id) { hit in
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
        .refreshable { await model.becomeActive(); await load() }
        .accessibilityIdentifier("notes")
    }

    private func note(_ row: NoteRow) -> some View {
        NoteRowView(row: row).noteActions(id: row.node.id, title: row.node.title)
    }

    @ViewBuilder private var more: some View {
        if model.section == .recent || model.section == .all, rows.count == Int(limit) {
            ProgressView()
                .frame(maxWidth: .infinity)
                .listRowSeparator(.hidden)
                .listRowBackground(Color.clear)
                .onAppear { limit += 300 }
        }
    }

    @ViewBuilder private var empty: some View {
        if !query.isEmpty {
            if hits.isEmpty { ContentUnavailableView.search(text: query) }
        } else if loaded, rows.isEmpty, deleted.isEmpty {
            switch model.section {
            case .deleted:
                EmptyState(glyph: .delete, title: "Nothing deleted", message: "Notes you delete wait here, and you can bring them back.")
            case .project:
                EmptyState(glyph: .folder, title: "No notes yet", message: "Notes you write here become part of this project.")
            default:
                EmptyState(glyph: .knode, title: "Your memory starts here", message: "Write a note, record a thought, or save something from another app with Share.")
            }
        }
    }

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        if width == .compact {
            if showsSpaces { ToolbarItem(placement: .topBarTrailing) { SpaceMenu() } }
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
            switch model.section ?? .recent {
            case .recent: rows = try await model.store.recent(limit: limit)
            case .all:
                rows = try await model.store.recent(limit: limit)
            case .project(let id, _): rows = try await model.store.notes(ofProject: id)
            case .tag(let tag): rows = try await model.store.notes(tagged: tag)
            case .deleted: deleted = try await model.store.deleted()
            }
            loaded = true
        } catch { model.show(error) }
    }

    private func search() async {
        guard !query.isEmpty else { hits = []; return }
        // A letter that is followed by another is not worth a search.
        try? await Task.sleep(for: .milliseconds(80))
        guard !Task.isCancelled else { return }
        let found = (try? await model.store.search(query)) ?? []
        if !Task.isCancelled { hits = found }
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
            KIcon(glyph, points: 42, color: .kIndigo).accessibilityHidden(true)
            Text(title).font(KFont.text(.title3, .semibold))
            Text(message).font(KFont.text(.subheadline)).foregroundStyle(Color.kMuted).multilineTextAlignment(.center)
        }
        .padding(.horizontal, 40)
        .frame(maxWidth: 420)
    }
}

/// A note in a list: its title, the start of its text and who changed it when.
struct NoteRowView: View {
    var row: NoteRow
    /// The words looked for, to mark them.
    var query = ""
    @Environment(AppModel.self) private var model

    var body: some View {
        NavigationLink(value: NoteRoute.note(row.node.id)) {
            VStack(alignment: .leading, spacing: 4) {
                Text(row.node.title).font(KFont.text(.body, .semibold)).lineLimit(2)
                if !excerpt.characters.isEmpty {
                    Text(excerpt).font(KFont.text(.subheadline)).foregroundStyle(Color.kMuted).lineLimit(2)
                }
                HStack(spacing: 6) {
                    Image(glyph: .kind(row.node.kind), points: 12).accessibilityHidden(true)
                    Text(Date(unixMilliseconds: row.node.updatedAt).ago)
                    if row.node.updatedBy.kind == .agent {
                        Text(verbatim: "·")
                        Text(verbatim: row.node.updatedBy.actor).lineLimit(1)
                    }
                }
                .kLabel(12)
                .foregroundStyle(Color.kMuted)
                .padding(.top, 2)
            }
            .padding(.vertical, 4)
        }
        .navigationLinkIndicatorVisibility(.hidden)
        .listRowBackground(model.route == .note(row.node.id) ? Color.kHighlight : .clear)
        .listRowSeparatorTint(Color.kLine)
        .accessibilityElement(children: .combine)
    }

    private var excerpt: AttributedString { Excerpt.attributed(row.excerpt, query: query) }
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
                piece.backgroundColor = Color.kIndigo.opacity(0.28)
            }
            out += piece
        }
        return out
    }
}

private struct DeletedRow: View {
    @Environment(AppModel.self) private var model
    var note: DeletedNote

    var body: some View {
        HStack {
            VStack(alignment: .leading, spacing: 4) {
                Text(note.title).font(KFont.text(.body, .semibold)).lineLimit(2)
                Text(Date(unixMilliseconds: note.deletedAt).ago)
                    .kLabel(12).foregroundStyle(Color.kMuted)
            }
            Spacer()
            Button("Bring Back") { Task { await model.bringBack(note) } }
                .font(KFont.text(.subheadline, .semibold))
                .buttonStyle(.bordered)
        }
        .listRowBackground(Color.clear)
        .listRowSeparatorTint(Color.kLine)
    }
}

extension View {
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
                Button(role: .destructive) { delete() } label: { KLabel("Delete", glyph: .delete) }
                    .tint(Color.kDanger)
            }
            .contextMenu {
                Button { model.openNote(id) } label: { KLabel("Open", glyph: .note) }
                Button { UIPasteboard.general.string = "[[\(title)]]" } label: { KLabel("Copy Link", glyph: .link) }
                Divider()
                Button(role: .destructive) { delete() } label: { KLabel("Delete", glyph: .delete) }
            }
    }

    private func delete() { Task { await model.delete(id, title: title) } }
}
