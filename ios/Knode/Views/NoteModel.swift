import KnodeCore
import Observation
import SwiftUI

/// The note on screen: what is read, what is being written, and saving it by itself.
@MainActor
@Observable
final class NoteModel {
    let store: SpaceStore
    private let app: AppModel
    private let space: String
    /// This visit to the note, under which its text is kept until the space has it.
    @ObservationIgnored private(set) var key = UUID()
    /// Where a new note goes: a project or a tag that was open when it was started.
    private let section: ListSection

    private(set) var node: Node?
    private(set) var attachments: [Attachment] = []
    private(set) var links: [NodeLink] = []
    /// Who made the last change, when other people write in the space.
    private(set) var author: ChangeAuthor?
    /// The note is not in the space, or not any more.
    private(set) var isMissing = false
    var title: String { didSet { if title != oldValue { edited() } } }
    /// The references to notes of other spaces that lead somewhere, with where each space is.
    private(set) var followed: [CrossReference.Target: URL] = [:]
    var body: String { didSet { if body != oldValue { edited() } } }
    var isEditing: Bool
    /// Where the editor puts the cursor when it opens, after a tap on the text.
    @ObservationIgnored var editFrom: Int?
    /// How far down the note the person was reading or writing, from 0 to 1, to go on there in the
    /// other. `nil` when all of it is on screen.
    @ObservationIgnored var place: Double?
    /// Where the editor was left with Done, for the reader to take once.
    @ObservationIgnored var returning: Double?

    /// The title made from the first line, while the person has not given it another: it follows
    /// the text, so a pause in the middle of a word never leaves half of it.
    @ObservationIgnored private var madeTitle: String?
    /// The title a new note was opened with, by a link to a note that does not exist. Alone it is
    /// nothing the person wrote, so looking at it leaves no note behind.
    @ObservationIgnored private var givenTitle: String?
    /// Text is being composed (Japanese, dictation), and nothing may be written over it.
    @ObservationIgnored var isComposing = false
    /// What was last read from or written to the space: what the next save is merged over.
    @ObservationIgnored private var savedTitle = ""
    @ObservationIgnored private var savedBody = ""
    /// A title as it was typed and as the space tidied it, without the space at its end. While the
    /// note is being written it stays as typed, or the next word would stick to the one before.
    @ObservationIgnored private var tidied: (typed: String, saved: String)?
    @ObservationIgnored private var pending: Task<Void, Never>?
    /// When the letters that are not saved yet began.
    @ObservationIgnored private var typingSince: ContinuousClock.Instant?
    @ObservationIgnored private var saving: Task<Void, Never>?
    @ObservationIgnored private let noteID: Node.ID?

    /// How long after the last letter a note is saved.
    static let pause = Duration.seconds(1.2)
    /// How long someone may type without a pause before what they wrote is saved.
    static let longest = Duration.seconds(5)
    /// How long after a save that failed it is tried again.
    static let retry = Duration.seconds(8)

    init(route: NoteRoute, app: AppModel) {
        self.app = app
        store = app.store
        space = app.space.id
        switch route {
        case .note(let id):
            noteID = id
            section = .recent
            title = ""
            isEditing = false
        case .draft(let id, let title, let section, let isWanted):
            noteID = nil
            key = id
            self.section = section
            self.title = title
            givenTitle = isWanted ? nil : title
            isEditing = true
        }
        body = ""
    }

    var isDirty: Bool { title != savedTitle || body != savedBody }

    /// Reads the note again, unless there is something of the person's still to save.
    func load() async {
        guard let id = node?.id ?? noteID ?? app.unsaved.made[key] else { return }
        do {
            let fresh = try await store.node(id)
            let attachments = try await store.attachments(of: id)
            let links = try await store.links(of: id)
            followed = try await references(of: id)
            self.attachments = attachments
            self.links = links
            isMissing = false
            // Without an `await` in between, nothing typed meanwhile is lost.
            if node == nil, !isDirty, let kept = app.unsaved.note(changing: id, in: space) {
                // A save failed on an earlier visit: the text goes on from there.
                key = kept.id
                node = fresh
                savedTitle = kept.baseTitle
                savedBody = kept.baseBody
                title = kept.title
                body = kept.body
                edited()
            } else if !isDirty, !isComposing {
                node = fresh
                show(fresh)
            }
            await findAuthor(of: id)
        } catch StoreError.notFound {
            // Deleted while it was being written: what was typed becomes a note again.
            if isDirty { await save() } else { isMissing = true }
        } catch { app.show(error) }
    }

    private func references(of id: Node.ID) async throws -> [CrossReference.Target: URL] {
        let found = try await store.references(of: id)
        return Dictionary(found.map {
            (CrossReference.Target(space: $0.spaceId, node: $0.node), URL(filePath: $0.spacePath, directoryHint: .isDirectory))
        }, uniquingKeysWith: { first, _ in first })
    }

    private func findAuthor(of id: Node.ID) async {
        guard app.sync.isShared(space), let change = try? await store.lastChange(of: id) else { author = nil; return }
        author = await app.sync.authors(of: [change], in: space)[change]
    }

    /// The versions of the note, and who made each when other people write in the space.
    func history() async throws -> (versions: [NoteVersion], authors: [Int64: ChangeAuthor]) {
        await save()
        guard let id = node?.id else { return ([], [:]) }
        let versions = try await store.history(of: id)
        return (versions, await app.sync.authors(of: versions.compactMap(\.changeId), in: space))
    }

    /// The note as the space has it, with nothing left to save.
    private func show(_ node: Node) {
        savedBody = node.body
        body = node.body
        if isEditing, let tidied, title == tidied.typed, node.title == tidied.saved { return }
        tidied = nil
        savedTitle = node.title
        title = node.title
    }

    /// Takes the text of the editor, typed over `shown`. When the text was merged with a change of
    /// someone else and the editor did not show that yet, the next save merges it again.
    func type(_ text: String, over shown: String) {
        if body != shown { savedBody = shown }
        body = text
    }

    private func edited() {
        guard isDirty else { return }
        // Someone who types without a pause is saved all the same, now and then.
        let since = typingSince ?? .now
        typingSince = since
        saveLater(max(.zero, min(Self.pause, Self.longest - since.duration(to: .now))))
    }

    private func saveLater(_ delay: Duration) {
        pending?.cancel()
        pending = Task { [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled else { return }
            await self?.save()
        }
    }

    /// Writes what changed, after any save still running. A new note is created by its first save;
    /// one left empty is never written.
    func save() async {
        pending?.cancel()
        typingSince = nil
        let previous = saving
        let task = Task {
            await previous?.value
            await write()
        }
        saving = task
        await task.value
    }

    /// Whether the title is made from the text and not by the person.
    private var makesTitle: Bool {
        node == nil && noteID == nil ? Self.isBlank(title) || title == madeTitle : madeTitle != nil && title == madeTitle
    }

    private static func isBlank(_ text: String) -> Bool { text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    /// What there is to write, or nil when there is nothing.
    private var unsaved: UnsavedNote? {
        guard isDirty else { return nil }
        let id = node?.id ?? noteID
        if id == nil, Self.isBlank(title) || title == givenTitle, Self.isBlank(body) { return nil }
        let made = makesTitle ? Saver.title(from: body) : ""
        return UnsavedNote(
            id: key, space: space, node: id, title: !made.isEmpty ? made : Self.isBlank(title) ? savedTitle : title, body: body,
            baseTitle: tidied.flatMap { $0.typed == savedTitle ? $0.saved : nil } ?? savedTitle, baseBody: savedBody, section: section
        )
    }

    /// Puts what is not saved yet in a file, at once.
    func keep() { if let unsaved { app.unsaved.keep(unsaved) } }

    private func write() async {
        guard let sent = unsaved else { return }
        let title = title
        let makesTitle = makesTitle
        app.unsaved.keep(sent)
        do {
            let (saved, isNew) = try await store.write(sent, known: app.unsaved.made[key], again: app.unsaved.failed.contains(key))
            if isNew, sent.node != nil { app.toast = Toast(message: "The note had been deleted. Your text is in a new one.") }
            app.unsaved.saved(key, as: saved.id)
            node = saved
            isMissing = false
            madeTitle = makesTitle ? saved.title : nil
            if !makesTitle, Self.isBlank(title) {
                savedTitle = title
            } else if !makesTitle, isEditing {
                tidied = (title, saved.title)
                savedTitle = title
            } else {
                tidied = nil
                savedTitle = saved.title
                // The core trims the title: what is on screen follows only if nothing was typed since.
                if self.title == title { self.title = saved.title }
            }
            if body == sent.body, !isComposing {
                savedBody = saved.body
                body = saved.body
            } else {
                savedBody = sent.body
            }
            app.changed()
            links = (try? await store.links(of: saved.id)) ?? links
            followed = (try? await references(of: saved.id)) ?? followed
        } catch {
            app.couldNotSave(sent, error)
            // A space that can only be read now takes it no better in a moment.
            if error as? StoreError == .readOnly { isEditing = false } else { saveLater(Self.retry) }
        }
    }

    /// Forgets what is not saved, once the person has it somewhere else.
    func discard() {
        pending?.cancel()
        if let node { show(node) } else { savedTitle = ""; savedBody = ""; title = ""; body = "" }
    }

    /// Ends a visit to the note: whatever is not saved yet is.
    func finish() async {
        await save()
        // A note whose title was emptied keeps the one it had.
        // One the space tidied is shown as the space has it.
        if let node, Self.isBlank(title) || tidied?.typed == title, !isDirty { savedTitle = node.title; title = node.title }
        tidied = nil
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

    /// Whether the person may change it.
    var canWrite: Bool { app.sync.canWrite(in: space) }

    /// Ticks or clears the task at `index`, counted from the top of the note.
    func toggleTask(_ index: Int) async {
        guard canWrite else { return app.sayReadOnly() }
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
            show(restored)
            app.changed()
            await load()
            app.toast = Toast(message: "This version is back")
        } catch { app.show(error) }
    }

    /// How many files are being added now.
    private(set) var adding = 0

    /// Attaches files and returns how the text shows them, `![[name]]` each on a line. Those that
    /// cannot be read or kept are said together at the end.
    func attach(_ files: [FileToAdd]) async -> String {
        guard !files.isEmpty else { return "" }
        adding += files.count
        AccessibilityNotification.Announcement(String(localized: "Adding \(files.count) files…")).post()
        var lines: [String] = []
        var failed: [(name: String?, why: String)] = []
        for file in files {
            do {
                let url = try await file.read()
                try Saver.checkSize(of: url)
                if node == nil, title.isEmpty, body.isEmpty { title = url.deletingPathExtension().lastPathComponent }
                givenTitle = nil
                await save()
                // A new note whose save failed, which was said.
                guard let id = node?.id ?? noteID else { adding -= 1; continue }
                let attached = try await store.attach(url, to: id)
                lines.append("![[\(attached.name)]]")
                attachments = (try? await store.attachments(of: id)) ?? attachments
            } catch { failed.append((file.name, error.localizedDescription)) }
            adding -= 1
        }
        if !failed.isEmpty { app.error = Self.whatFailed(failed) }
        return lines.joined(separator: "\n")
    }

    static func whatFailed(_ files: [(name: String?, why: String)]) -> String {
        let names = files.compactMap(\.name).map { String(localized: "“\($0)”") }
        // The library of photos gives no name to one it could not hand over.
        let unnamed = files.count - names.count
        var what = names
        if unnamed > 0 { what.append(String(localized: "\(unnamed) photos or videos")) }
        let reasons = files.map(\.why).reduce(into: [String]()) { if !$0.contains($1) { $0.append($1) } }
        return String(localized: "Not added to the note: \(what.formatted(.list(type: .and))).") + "\n\n" + reasons.joined(separator: "\n")
    }

    /// Takes a file out of the note and out of its text, and offers to put it back.
    func remove(_ attachment: Attachment) async {
        await save()
        guard canWrite, let id = node?.id, !isDirty else { return }
        let before = body
        do {
            let change = try await store.detach(attachment.name, from: id)
            attachments.removeAll { $0.name == attachment.name }
            body = Embeds.remove(attachment.name, from: before)
            await save()
            app.changed()
            let after = body
            var putBack: (@MainActor () async -> Void)?
            if let change {
                putBack = { [app, store] in
                    do {
                        try await store.undo(change)
                        // Merged with what was written meanwhile.
                        if before != after { _ = try await store.update(id, title: nil, body: before, over: after) }
                    } catch { app.show(error) }
                    app.changed()
                }
            }
            app.toast = Toast(message: "Removed “\(attachment.name)”", undo: putBack)
            AccessibilityNotification.Announcement(String(localized: "Removed “\(attachment.name)”")).post()
        } catch { app.show(error) }
    }

    /// The attachments the text does not already show.
    var looseAttachments: [Attachment] {
        attachments.filter { !body.contains("![[\($0.name)") }
    }
}

/// A file someone chose for a note, which may take a while to come: a video in iCloud, for one.
struct FileToAdd {
    /// Nil when it is not known before it is read.
    var name: String?
    var read: () async throws -> URL

    init(name: String?, read: @escaping () async throws -> URL) { (self.name, self.read) = (name, read) }

    /// One the app has already.
    init(_ url: URL) { self.init(name: url.lastPathComponent) { url } }
}

/// The files a Markdown text shows, `![[name]]`.
enum Embeds {
    /// The text without those of one file. A line that had nothing else goes, with the empty one
    /// after it. Fenced code stays as it is.
    static func remove(_ name: String, from markdown: String) -> String {
        var lines: [String] = []
        var fenced = false
        var dropsEmpty = false
        for line in markdown.components(separatedBy: "\n") {
            if line.drop(while: { $0 == " " || $0 == "\t" }).hasPrefix("```") { fenced.toggle() }
            let isEmpty = line.allSatisfy(\.isWhitespace)
            if dropsEmpty, isEmpty { dropsEmpty = false; continue }
            dropsEmpty = false
            guard !fenced, line.contains("![[" + name) else { lines.append(line); continue }
            var left = line.replacing("![[\(name)]]", with: "")
            // With a width or a caption: `![[name|300]]`.
            while let start = left.range(of: "![[\(name)|"), let end = left.range(of: "]]", range: start.upperBound..<left.endIndex) {
                left.removeSubrange(start.lowerBound..<end.upperBound)
            }
            if left != line, left.allSatisfy(\.isWhitespace) {
                dropsEmpty = lines.last.map { $0.allSatisfy(\.isWhitespace) } ?? true
            } else { lines.append(left) }
        }
        return lines.joined(separator: "\n")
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
            // One still empty is no task for the reader, which trims lines and shows it as text.
            guard !rest.dropFirst(box.count).allSatisfy(\.isWhitespace) else { continue }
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
