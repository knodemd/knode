import Foundation

struct ImportGroup: Codable, Equatable, Identifiable {
    var id: String
    var name: String
}

struct ImportDocument: Codable, Equatable, Identifiable {
    var path: String
    var title: String
    var project: String
    var include: Bool
    var digest: String
    /// The repository inside the source that tracks this document, when it starts unchecked for that reason.
    var repository: String?
    var id: String { path }
}

struct ImportSourceFile: Codable, Equatable {
    var path: String
    var digest: String
}

/// The proposal `knode onboard analyze` prints and `apply` takes back, reviewed.
struct ImportPlan: Codable, Equatable {
    var version = 1
    var mode = "vault"
    /// The folder of a plan with one source.
    var source: String?
    /// The folders of a plan with several, by the name its documents' paths start with.
    var mounts: [String: String]?
    var groups: [ImportGroup] = []
    var documents: [ImportDocument] = []
    var files: [ImportSourceFile] = []
    var warnings: [String] = []
    /// The warnings with keys, from a core that has them.
    var notices: [CoreNotice]?

    /// The warnings in the app's language.
    var warningTexts: [String] { notices.map { $0.map(\.text) } ?? warnings }

    /// The folders the plan reads.
    var folders: [URL] {
        let paths = source.map { [$0] } ?? (mounts ?? [:]).values.sorted()
        return paths.map { URL(filePath: $0, directoryHint: .isDirectory) }
    }

    /// Whether `folder` is one of the folders the plan reads, or inside one.
    func reads(_ folder: URL) -> Bool {
        let chosen = folder.resolvingSymlinksInPath().pathComponents
        return folders.contains { chosen.starts(with: $0.resolvingSymlinksInPath().pathComponents) }
    }

    /// The arguments that name `sources`, each on its own.
    static func arguments(for sources: [URL]) -> [String] {
        sources.flatMap { ["--source", $0.path(percentEncoded: false)] }
    }

    /// `sources` with `folder` added: not twice, and not one inside another, which would bring
    /// the same notes in twice.
    static func adding(_ folder: URL, to sources: [URL]) -> [URL] {
        func parts(_ url: URL) -> [String] { url.resolvingSymlinksInPath().standardizedFileURL.pathComponents }
        let new = parts(folder)
        if sources.contains(where: { new.starts(with: parts($0)) }) { return sources }
        return sources.filter { !parts($0).starts(with: new) } + [folder]
    }
}

/// Where the conversations held in the folder of one project go today, as
/// `knode onboard destinations` prints it.
struct ProjectDestination: Decodable, Equatable, Identifiable {
    struct Mapped: Decodable, Equatable {
        var spaceName: String
        var path: String
        var capture: Bool
        var spaceCapture: Bool?

        enum CodingKeys: String, CodingKey {
            case path, capture
            case spaceName = "space_name"
            case spaceCapture = "space_capture"
        }
    }

    var project: String
    var folder: String
    var mapped: [Mapped]
    var id: String { folder }

    /// Whether more than one space has the folder.
    var isAmbiguous: Bool { mapped.count > 1 }

    /// Where its conversations go, in a sentence.
    var text: String {
        let names = mapped.map { String(localized: "\u{201C}\($0.spaceName)\u{201D}") }.formatted(.list(type: .and))
        switch mapped.count {
        case 0: return String(localized: "Not a project folder of any space.")
        case 1 where !(mapped[0].capture && mapped[0].spaceCapture ?? true):
            return String(localized: "Already in \(names) through \(mapped[0].path), with capture off.")
        case 1: return String(localized: "Already in \(names) through \(mapped[0].path). New conversations keep going there.")
        default: return String(localized: "Already in \(names). New conversations go to each of them where capture is on.")
        }
    }
}

/// What `knode instructions --json` prints: the file, the block Knode manages in it, and the
/// whole file before and after.
struct InstructionsPreview: Decodable, Equatable {
    var file: String
    var exists: Bool
    var upToDate: Bool
    var block: String
    var current: String
    var proposed: String
    var applied: Bool
    var backup: String?
    var loading: String

    enum CodingKeys: String, CodingKey {
        case file, exists, block, current, proposed, applied, backup, loading
        case upToDate = "up_to_date"
    }

    /// The agents whose project instructions Knode writes.
    static let agents: [ConnectableAgent] = [.codex, .claudeCode]

    static func arguments(agent: ConnectableAgent, project: URL, apply: Bool) -> [String] {
        ["instructions", agent.rawValue, "--project", project.path(percentEncoded: false), "--json"] + (apply ? ["--apply"] : [])
    }

    static func decode(_ text: String) throws -> InstructionsPreview {
        try JSONDecoder().decode(InstructionsPreview.self, from: Data(text.utf8))
    }

    /// What installing does to the file, in a sentence.
    var change: String {
        let name = URL(filePath: file).lastPathComponent
        if applied {
            guard let backup else { return String(localized: "Installed in \(name).") }
            return String(localized: "Installed in \(name). The file as it was: \(URL(filePath: backup).lastPathComponent).")
        }
        if upToDate { return String(localized: "\(name) already has these instructions.") }
        if !exists { return String(localized: "Creates \(name) with this text and nothing else.") }
        return current.contains("knode:workflow:start")
            ? String(localized: "Replaces the text Knode wrote in \(name) before. The rest of the file stays as it is.")
            : String(localized: "Adds this text at the end of \(name). The \(current.split(separator: "\n", omittingEmptySubsequences: false).count) lines it has stay as they are.")
    }
}
