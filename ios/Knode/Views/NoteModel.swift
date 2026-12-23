import KnodeCore
import Observation
import SwiftUI

/// The note on screen: what is read, what is being written, and saving it by itself.
@MainActor
@Observable
final class NoteModel {
    let store: SpaceStore
    private let app: AppModel
    /// Where a new note goes: a project or a tag that was open when it was started.
    private let section: ListSection

    private(set) var node: Node?
    private(set) var attachments: [Attachment] = []
    private(set) var links: [NodeLink] = []
    /// The note is not in the space, or not any more.
    private(set) var isMissing = false
    var title: String { didSet { if title != oldValue { edited() } } }
    var body: String { didSet { if body != oldValue { edited() } } }
    var isEditing: Bool

    /// What was last read from or written to the space.
    @ObservationIgnored private var savedTitle = ""
    @ObservationIgnored private var savedBody = ""
    @ObservationIgnored private var pending: Task<Void, Never>?
    @ObservationIgnored private var saving: Task<Void, Never>?
    @ObservationIgnored private let noteID: Node.ID?

    /// How long after the last letter a note is saved.
    static let pause = Duration.seconds(1.2)

    init(route: NoteRoute, app: AppModel) {
        self.app = app
        store = app.store
        switch route {
        case .note(let id):
            noteID = id
            section = .recent
            title = ""
            isEditing = false
        case .draft(_, let title, let section):
            noteID = nil
            self.section = section
            self.title = title
            isEditing = true
        }
        body = ""
    }

    var isDirty: Bool { title != savedTitle || body != savedBody }

    /// Reads the note again, unless there is something of the person's still to save.
    func load() async {
        guard let id = node?.id ?? noteID else { return }
        do {
            let fresh = try await store.node(id)
            let attachments = try await store.attachments(of: id)
            let links = try await store.links(of: id)
            self.attachments = attachments
            self.links = links
            isMissing = false
            // Without an `await` in between, nothing typed meanwhile is lost.
            if node == nil || !isDirty {
                node = fresh
                savedTitle = fresh.title
                savedBody = fresh.body
                title = fresh.title
                body = fresh.body
            }
        } catch StoreError.notFound {
            pending?.cancel()
            savedTitle = title
            savedBody = body
            isMissing = true
        } catch { app.show(error) }
    }

    private func edited() {
        guard isDirty else { return }
        pending?.cancel()
        pending = Task { [weak self] in
            try? await Task.sleep(for: Self.pause)
            guard !Task.isCancelled else { return }
            await self?.save()
        }
    }

    /// Writes what changed, after any save still running. A new note is created by its first save;
    /// one left empty is never written.
    func save() async {
        pending?.cancel()
        let previous = saving
        let task = Task {
            await previous?.value
            await write()
        }
        saving = task
        await task.value
    }

    private func write() async {
        guard isDirty, !isMissing else { return }
        let title = title
        let body = body
        let blank = title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        do {
            if let node {
                let saved = try await store.update(
                    node.id, title: blank || title == savedTitle ? nil : title, body: body == savedBody ? nil : body
                )
                self.node = saved
                savedTitle = blank ? title : saved.title
                // The core trims the title: what is on screen follows only if nothing was typed since.
                if !blank, self.title == title, saved.title != title { self.title = saved.title }
            } else {
                guard !blank || !body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
                try await create(title: blank ? Saver.title(from: body) : title, body: body)
                savedTitle = title
            }
            savedBody = body
            app.changed()
            links = (try? await store.links(of: node?.id ?? "")) ?? links
        } catch StoreError.notFound {
            isMissing = true
        } catch { app.show(error) }
    }

    private func create(title: String, body: String) async throws {
        var made = try await store.create(title: title.isEmpty ? Saver.untitled : title, body: body)
        switch section {
        case .project(let id, _): try await store.addToProject(made.id, project: id)
        case .tag(let tag): made = try await store.setTags([tag], of: made.id)
        default: break
        }
        node = made
    }

    /// Ends a visit to the note: whatever is not saved yet is.
    func finish() async {
        await save()
        // A note whose title was emptied keeps the one it had.
        if let node, title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { title = node.title; savedTitle = node.title }
    }

    // MARK: Changes other than typing

    func setTags(_ tags: [String]) async {
        await save()
        guard let id = node?.id else { return }
        do {
            node = try await store.setTags(tags, of: id)
            app.changed()
        } catch { app.show(error) }
    }

    /// Ticks or clears the task at `index`, counted from the top of the note.
    func toggleTask(_ index: Int) async {
        guard let changed = TaskList.toggle(index, in: body) else { return }
        UISelectionFeedbackGenerator().selectionChanged()
        body = changed
        await save()
    }

    func restore(_ version: NoteVersion) async {
        await save()
        guard let id = node?.id else { return }
        do {
            let restored = try await store.restore(id, to: version.seq)
            node = restored
            savedTitle = restored.title
            savedBody = restored.body
            title = restored.title
            body = restored.body
            app.changed()
            await load()
            app.toast = Toast(message: "This version is back")
        } catch { app.show(error) }
    }

    /// Attaches files and returns how the text shows them, `![[name]]` each on a line.
    func attach(_ files: [URL]) async -> String {
        if node == nil, title.isEmpty, body.isEmpty, let first = files.first { title = first.deletingPathExtension().lastPathComponent }
        await save()
        guard let id = node?.id else { return "" }
        var lines: [String] = []
        for file in files {
            do {
                let attached = try await store.attach(file, to: id)
                lines.append("![[\(attached.name)]]")
            } catch { app.show(error) }
        }
        attachments = (try? await store.attachments(of: id)) ?? attachments
        return lines.joined(separator: "\n")
    }

    /// The attachments the text does not already show.
    var looseAttachments: [Attachment] {
        attachments.filter { !body.contains("![[\($0.name)") }
    }
}

/// The checkboxes of a Markdown text.
enum TaskList {
    /// The text with its `index`th task ticked or cleared, or nil when it has no such task. Lines in
    /// fenced code are not tasks.
    static func toggle(_ index: Int, in markdown: String) -> String? {
        var lines = markdown.components(separatedBy: "\n")
        var found = 0
        var fenced = false
        for position in lines.indices {
            let line = lines[position].drop { $0 == " " || $0 == "\t" }
            if line.hasPrefix("```") { fenced.toggle(); continue }
            guard !fenced, let marker = line.first, "-*+".contains(marker) else { continue }
            let rest = line.dropFirst()
            guard let box = [" [ ] ", " [x] ", " [X] "].first(where: rest.hasPrefix) else { continue }
            if found == index {
                let mark = lines[position].index(line.startIndex, offsetBy: 3)
                lines[position].replaceSubrange(mark...mark, with: box == " [ ] " ? "x" : " ")
                return lines.joined(separator: "\n")
            }
            found += 1
        }
        return nil
    }
}
