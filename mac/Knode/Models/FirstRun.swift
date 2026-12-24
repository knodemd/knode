import Foundation

extension AppModel {
    /// The spaces agents can use now.
    var usableSpaces: [SpaceItem] { sidebarSpaces.filter { !$0.isExample && !$0.isMissing } }

    /// The spaces that are not on this Mac now, such as those on a disk that is not connected.
    var awaySpaces: [SpaceItem] { sidebarSpaces.filter { !$0.isExample && $0.isMissing } }

    /// Creates the first space, in the folder for spaces, as the one for agents and capture, so
    /// the agents connected next have somewhere to save. Returns where it is. A space that is
    /// away keeps being the one for agents.
    func createFirstSpace(named name: String) async -> URL? {
        let before = Set(spaces.map(\.id))
        await createSpace(named: name, in: settings.spacesFolder, makeDefault: awaySpaces.isEmpty)
        guard let space = selectedSpace, !before.contains(space.id) else { return nil }
        return space.url
    }
}

/// Notes already on this Mac that Knode can bring in, as `knode onboard found --json` lists them.
struct FoundNotes: Decodable, Equatable, Identifiable, Sendable {
    /// `obsidian_vault`, `claude_code_memory`, or a kind of a newer version.
    var kind: String
    var name: String
    var path: String
    var notes: Int?

    var id: String { path }
    var url: URL { URL(filePath: path, directoryHint: .isDirectory) }

    static let arguments = ["onboard", "found", "--json"]

    static func decodeList(_ text: String) throws -> [FoundNotes] {
        try JSONDecoder().decode([FoundNotes].self, from: KnodeOutput.json(in: text))
    }

    /// The vaults to offer, without those `sources` already has.
    static func vaults(_ all: [FoundNotes], notIn sources: [URL]) -> [FoundNotes] {
        all.filter { $0.kind == "obsidian_vault" && ImportPlan.adding($0.url, to: sources) != sources }
    }

    static func memory(_ all: [FoundNotes]) -> FoundNotes? {
        all.first { $0.kind == "claude_code_memory" }
    }
}

/// What importing Claude Code's memory did, as `knode import --from claude-code-memory --json`
/// prints it.
struct MemoryImport: Decodable, Equatable, Sendable {
    var created: Int
    var updated: Int
    /// Notes the space already had as they are.
    var unchanged: Int
    /// Notes edited in Knode since they were imported, kept as they are.
    var edited: Int

    /// What it did, in a sentence.
    var text: String {
        created + updated == 0
            ? String(localized: "Nothing new: this space already has Claude Code's memory.")
            : String(localized: "Brought in \(created + updated) notes from Claude Code's memory.")
    }

    static func arguments(into space: URL) -> [String] {
        ["--space", space.path(percentEncoded: false), "import", "--from", "claude-code-memory", "--json"]
    }

    static func decode(_ text: String) throws -> MemoryImport {
        try JSONDecoder().decode(MemoryImport.self, from: KnodeOutput.json(in: text))
    }
}
