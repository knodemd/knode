import Foundation
import KnodeCore
import Synchronization

/// One space on this device: every read and write of the app and of the share extension goes
/// through the Rust core from here.
///
/// The core is synchronous, so its calls run in turn on a queue of their own, never on the main
/// thread. The space is opened by the first call that needs it and let go by `release()`. While the
/// app is suspended its `SpaceGate` keeps every space closed.
final class SpaceStore: Sendable {
    /// The most rows a list reads.
    static let listLimit: UInt32 = 5_000
    static let searchLimit: UInt32 = 100

    let url: URL
    /// Who the app writes as, in the provenance of every change.
    var author: Provenance { Provenance(kind: .person, actor: person.withLock { $0 }, session: nil, source: nil) }
    private let person: Mutex<String>
    private let gate: SpaceGate
    private let core = Mutex<KnodeSpace?>(nil)
    private let queue = DispatchQueue(label: "md.knode.core", qos: .userInitiated)

    init(url: URL, person: String, gate: SpaceGate = SpaceGate()) {
        self.url = url
        self.person = Mutex(person)
        self.gate = gate
        gate.register(self)
    }

    /// The person changed their name: the same store writes under the new one, so a note that is
    /// open never keeps a second connection to the space.
    func setPerson(_ name: String) { person.withLock { $0 = name } }

    /// Runs a call into the core off the main thread, with its errors as `StoreError`.
    func run<T: Sendable>(_ work: @escaping @Sendable (KnodeSpace) throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { continuation in
            gate.pass(on: queue) { [self] in
                do {
                    let space = try core.withLock { core in
                        if let core { return core }
                        let opened = try KnodeSpace.open(path: url.path(percentEncoded: false))
                        core = opened
                        return opened
                    }
                    continuation.resume(returning: try work(space))
                } catch let error as KnodeError {
                    continuation.resume(throwing: StoreError(error))
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
    }

    /// Lets go of the files of the space, once the calls already asked for are done.
    func release() async {
        await withCheckedContinuation { continuation in
            queue.async { [self] in
                core.withLock { $0 = nil }
                continuation.resume()
            }
        }
    }

    // MARK: Lists

    func recent(limit: UInt32 = listLimit) async throws -> [NoteRow] {
        try await run { try $0.recent(limit: limit) }
    }

    func projects() async throws -> [Project] {
        try await run { try $0.projects() }
    }

    func notes(ofProject id: Node.ID) async throws -> [NoteRow] {
        try await run { try $0.projectNotes(id: id, limit: Self.listLimit) }
    }

    func tags() async throws -> [TagCount] {
        try await run { try $0.tags() }
    }

    func notes(tagged tag: String) async throws -> [NoteRow] {
        try await run { try $0.tagged(tag: tag, limit: Self.listLimit) }
    }

    func deleted() async throws -> [DeletedNote] {
        try await run { try $0.deletedNodes(limit: 500) }
    }

    /// Full-text search over titles and text, best match first. Every word must appear, the last
    /// one also as the start of a word, so results come while typing.
    func search(_ query: String, limit: UInt32 = searchLimit) async throws -> [SearchHit] {
        try await run { try $0.search(query: query, limit: limit) }
    }

    /// The same by words and by meaning together, when there is a meaning to look for and the space
    /// is indexed.
    func search(_ query: String, meaning: MeaningQuery?, limit: UInt32 = searchLimit) async throws -> MeaningResults {
        try await run { try $0.searchByMeaning(query: query, meaning: meaning, limit: limit) }
    }

    // MARK: Notes

    func node(_ id: Node.ID) async throws -> Node {
        guard let node = try await run({ try $0.getNode(id: id) }) else { throw StoreError.notFound }
        return node
    }

    /// The note a `[[link]]` with this title points at.
    func node(titled title: String) async throws -> Node.ID? {
        try await run { try $0.findByTitle(title: title).first?.id }
    }

    /// - Parameter source: where the text came from, such as the address of a shared page.
    func create(title: String, body: String, source: String? = nil) async throws -> Node {
        var by = author
        by.source = source
        let title = Self.linkable(title)
        let spaces = spaces
        return try await run { [by] in
            try $0.createNode(title: title, body: try $0.storingReferences(id: nil, body: body, spaces: spaces()), by: by)
        }
    }

    /// A title as the core takes it: what `[[links]]` are written with cannot be in one.
    static func linkable(_ title: String) -> String {
        title.replacing("[", with: "(").replacing("]", with: ")").replacing("|", with: "-")
    }

    /// Writes a body over `base`, the one its writer started from. What was written to the note
    /// meanwhile, such as the link to a transcript, stays: the core merges the two.
    func update(_ id: Node.ID, title: String?, body: String, over base: String) async throws -> Node {
        let author = author
        let title = title.flatMap(Self.title)
        let spaces = spaces
        return try await run {
            let body = try $0.storingReferences(id: id, body: body, spaces: spaces())
            // What was just stored by id is so in the text the writer started from too.
            let base = try $0.storingReferences(id: id, body: base, spaces: spaces())
            return try $0.updateNodeFrom(id: id, base: base, title: title, body: body, by: author)
        }
    }

    /// A title to write, or nil for an empty one: the note keeps the one it has.
    private static func title(_ title: String) -> String? {
        title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : linkable(title)
    }

    @discardableResult
    func update(_ id: Node.ID, title: String? = nil, body: String? = nil) async throws -> Node {
        let author = author
        let title = title.flatMap(Self.title)
        let spaces = spaces
        return try await run { core in
            let body = try body.map { try core.storingReferences(id: id, body: $0, spaces: spaces()) }
            return try core.updateNode(id: id, title: title, body: body, by: author)
        }
    }

    /// Every space on this device, which a reference may lead to: they are all in one folder.
    private var spaces: @Sendable () -> [String] {
        let folder = url.deletingLastPathComponent()
        return {
            let entries = (try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)) ?? []
            return entries.filter { $0.pathExtension == "knode" }.map { $0.path(percentEncoded: false) }
        }
    }

    /// The references in a note's text to notes of other spaces that lead somewhere on this device.
    func references(of id: Node.ID) async throws -> [SpaceReference] {
        let spaces = spaces
        return try await run { try $0.references(id: id, spaces: spaces()) }
    }

    func setTags(_ tags: [String], of id: Node.ID) async throws -> Node {
        let author = author
        return try await run { try $0.setTags(id: id, tags: tags, by: author) }
    }

    /// Deletes a note and returns the change that did it, which `undo` takes.
    func delete(_ id: Node.ID) async throws -> Int64? {
        let author = author
        return try await run {
            try $0.deleteNode(id: id, by: author)
            return try $0.changesOf(id: id, limit: 1).first?.id
        }
    }

    func undo(_ change: Int64, force: Bool = false) async throws {
        let author = author
        _ = try await run { try $0.undo(change: change, by: author, force: force) }
    }

    func links(of id: Node.ID) async throws -> [NodeLink] {
        try await run { try $0.nodeLinks(id: id) }
    }

    /// The id of the last change to a note.
    func lastChange(of id: Node.ID) async throws -> Int64? {
        try await run { try $0.changesOf(id: id, limit: 1).first?.id }
    }

    /// Every version of a note, newest first.
    func history(of id: Node.ID) async throws -> [NoteVersion] {
        try await run { try $0.history(id: id).reversed() }
    }

    func restore(_ id: Node.ID, to version: Int64) async throws -> Node {
        let author = author
        return try await run { try $0.restore(id: id, seq: version, by: author) }
    }

    /// Erases a deleted note, with every version of it, for good: nothing brings it back. Only
    /// if it is still deleted at this version, the one the list gave.
    func erase(_ id: Node.ID, version: Int64) async throws {
        let author = author
        try await run { try $0.purge(id: id, version: version, by: author) }
    }

    func createProject(named title: String) async throws -> Node {
        let author = author
        return try await run { try $0.createProject(title: Self.linkable(title), by: author) }
    }

    func addToProject(_ id: Node.ID, project: Node.ID) async throws {
        let author = author
        _ = try await run { try $0.link(from: id, to: project, kind: "part-of", by: author) }
    }

    /// The projects a note is part of, in the order it was put in them.
    func projects(of id: Node.ID) async throws -> [Node.ID] {
        try await run { core in
            let projects = Set(try core.projects().map(\.node.id))
            return try core.linksFrom(id: id).filter { $0.kind == "part-of" && projects.contains($0.to) }.map(\.to)
        }
    }

    /// Makes a note part of these projects and of no other, and returns those it was part of.
    @discardableResult
    func move(_ id: Node.ID, to projects: [Node.ID]) async throws -> [Node.ID] {
        let before = try await self.projects(of: id)
        let author = author
        try await run { core in
            // The new ones first: a failure half way leaves the note in a project, never in none.
            for project in projects where !before.contains(project) { _ = try core.link(from: id, to: project, kind: "part-of", by: author) }
            for project in before where !projects.contains(project) { _ = try core.unlink(from: id, to: project, kind: "part-of", by: author) }
        }
        return before
    }

    // MARK: Attachments

    func attachments(of id: Node.ID) async throws -> [Attachment] {
        try await run { try $0.attachments(node: id) }
    }

    @discardableResult
    func attach(_ file: URL, to id: Node.ID) async throws -> Attachment {
        let author = author
        let path = file.path(percentEncoded: false)
        return try await run { try $0.attachFile(node: id, path: path, by: author) }
    }

    /// Takes a file out of a note and returns the change that did it, which `undo` takes; or nil
    /// when the file is not on this device, since then it cannot be put back.
    @discardableResult
    func detach(_ name: String, from id: Node.ID) async throws -> Int64? {
        let author = author
        return try await run {
            let isHere = try $0.attachmentPath(node: id, name: name) != nil
            guard try $0.detach(node: id, name: name, by: author), isHere else { return nil }
            return try $0.changesOf(id: id, limit: 1).first?.id
        }
    }

    /// The file of an attachment, under its own name so that previews and players know its type.
    /// The space keeps files named by their content; this is a link to one, in a temporary folder.
    func file(of attachment: Attachment) async throws -> URL? {
        let path = try await run { try $0.attachmentPath(node: attachment.nodeId, name: attachment.name) }
        guard let path else { return nil }
        let folder = FileManager.default.temporaryDirectory
            .appending(path: "Attachments/\(attachment.hash.suffix(24))", directoryHint: .isDirectory)
        let file = folder.appending(path: attachment.name.replacing("/", with: "-"))
        if FileManager.default.fileExists(atPath: file.path(percentEncoded: false)) { return file }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        // A copy, never a link: an app the file is opened in must not reach the one in the space.
        // On APFS a copy shares its blocks, so it takes no more room.
        try FileManager.default.copyItem(at: URL(filePath: path), to: file)
        return file
    }

    // MARK: The space

    func info() async throws -> SpaceInfo {
        try await run { try $0.info() }
    }

    func rename(to name: String) async throws {
        _ = try await run { try $0.rename(name: name) }
    }

    func icon() async throws -> String? {
        try await run { try $0.setting(key: "space.icon") }
    }

    func setIcon(_ icon: String?) async throws {
        let author = author
        _ = try await run { try $0.setSetting(key: "space.icon", value: icon, by: author) }
    }

    /// The bytes the space takes on this device.
    func size() async throws -> Int64 {
        Int64(clamping: try await run { try $0.storageSummary(top: 0).total })
    }
}
