import Foundation
import KnodeCore
import SwiftUI

// The records of the Rust core are the models of the app: these are the names and the small
// conveniences the screens use.

// The core has a `View` and a `Link` of its own: here those names are SwiftUI's.
typealias View = SwiftUI.View
typealias Link = SwiftUI.Link

typealias Node = KnodeCore.Node
typealias NoteRow = KnodeCore.RecentNode
typealias Project = KnodeCore.Project
typealias NodeLink = KnodeCore.NodeLink
typealias Attachment = KnodeCore.Attachment
typealias NoteVersion = KnodeCore.HistoryEntry
typealias DeletedNote = KnodeCore.DeletedNode
typealias TagCount = KnodeCore.TagCount

extension KnodeCore.Node: @retroactive Identifiable {}
extension KnodeCore.DeletedNode: @retroactive Identifiable {}

extension KnodeCore.RecentNode: @retroactive Identifiable {
    public var id: String { node.id }
}

extension KnodeCore.Project: @retroactive Identifiable {
    public var id: String { node.id }
}

extension [Project] {
    /// The projects in order, each followed by those that are part of it.
    var tree: [(project: Project, depth: Int)] {
        let ids = Set(map(\.id))
        let children = Dictionary(grouping: self) { $0.parent.flatMap { ids.contains($0) ? $0 : nil } }
        var out: [(Project, Int)] = []
        var seen: Set<String> = []
        func add(_ parent: String?, _ depth: Int) {
            for project in children[parent] ?? [] where seen.insert(project.id).inserted {
                out.append((project, Swift.min(depth, 3)))
                add(project.id, depth + 1)
            }
        }
        add(nil, 0)
        // Projects that are part of each other have no top: they are listed all the same.
        for project in self where seen.insert(project.id).inserted { out.append((project, 0)) }
        return out
    }

    /// Those a node can be part of: never itself, nor one inside it.
    func holding(_ node: Node.ID) -> [Project] {
        let parents = Dictionary(uniqueKeysWithValues: map { ($0.id, $0.parent) })
        return filter { project in
            var seen: Set<Node.ID> = []
            var at: Node.ID? = project.id
            while let id = at, seen.insert(id).inserted {
                if id == node { return false }
                at = parents[id] ?? nil
            }
            return true
        }
    }
}

extension KnodeCore.HistoryEntry: @retroactive Identifiable {
    public var id: Int64 { seq }
}

extension KnodeCore.TagCount: @retroactive Identifiable {
    public var id: String { tag }
}

extension KnodeCore.Attachment: @retroactive Identifiable {
    public var id: String { name }
}

extension KnodeCore.NodeLink: @retroactive Identifiable {
    public var id: String { "\(kind)|\(outgoing)|\(node)" }
}

extension Date {
    /// A date from Unix milliseconds, as the core stores them.
    init(unixMilliseconds: Int64) {
        self.init(timeIntervalSince1970: Double(unixMilliseconds) / 1000)
    }

    /// How long ago it was, in words. Seconds are noise: under a minute it is now.
    var ago: String {
        if abs(timeIntervalSinceNow) < 60 { return String(localized: "Now") }
        return formatted(.relative(presentation: .named))
    }

    var unixMilliseconds: Int64 { Int64((timeIntervalSince1970 * 1000).rounded()) }
}

/// What a node is, for its icon and for the few kinds that read differently.
enum NodeKind {
    static let note = "note"
    static let project = "project"
    static let photo = "photo"
    static let conversation = "conversation"
    static let meeting = "meeting"
    static let voiceMemo = "voice-memo"
    static let recording = "recording"
    static let transcript = "transcript"
}

/// Everything that can go wrong, said for a person.
enum StoreError: Error, LocalizedError, Equatable {
    case noContainer
    case notFound
    case newerFormat
    case alreadyExists(String)
    case tooLarge(String)
    /// Undoing would also undo later changes: ask before doing it again with `force`.
    case undoConflict(change: Int64)
    /// The person may only read the space.
    case readOnly
    /// Sync could not do something, by the stable code of the core. `offline` when it is enough to
    /// try again later.
    case sync(code: String, message: String)
    case other(String)

    init(_ error: KnodeError) {
        self = switch error {
        case .NotFound, .NotASpace, .ChangeNotFound: .notFound
        case .Unsupported: .newerFormat
        case .AlreadyExists(let path): .alreadyExists(URL(filePath: path).deletingPathExtension().lastPathComponent)
        case .UndoConflict(let change, _, _): .undoConflict(change: change)
        case .Invalid(let message), .Storage(let message), .CannotUndo(let message),
             .PersonOnly(let message), .Config(let message): .other(message)
        case .ReadOnly: .readOnly
        case .SyncOffline(let message): .sync(code: "offline", message: message)
        case .Sync(let code, let message): .sync(code: code, message: message)
        }
    }

    var errorDescription: String? {
        switch self {
        case .noContainer: String(localized: "Knode can't reach its storage on this device.")
        case .notFound: String(localized: "This note is no longer in the space.")
        case .newerFormat: String(localized: "This space was made by a newer version of Knode. Update the app to open it.")
        case .alreadyExists(let name): String(localized: "There is already a space called “\(name)”.")
        case .tooLarge(let name): String(localized: "“\(name)” is larger than 100 MB, the most a space keeps.")
        case .undoConflict: String(localized: "This note changed again afterwards. Undoing would also undo those later changes.")
        case .readOnly: String(localized: "You can only read this space. Ask someone who owns it to let you edit.")
        case .sync(let code, let message): CoreText.error(kind: "sync_\(code)", message: message)
        case .other(let message): String(localized: "The space couldn't be read or saved: \(message)")
        }
    }
}
