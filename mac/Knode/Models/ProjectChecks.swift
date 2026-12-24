import Foundation
import Observation
import SwiftUI

/// What `knode folders check --json` reports: for each project folder, the spaces its
/// conversations go to and what each connected agent may do there. The core decides; the app only
/// shows it. The check changes nothing.
struct ProjectsCheck: Decodable, Equatable, Sendable {
    var projects: [ProjectCheck]
    /// Whether Knode Service said what the agents may do.
    var accessKnown: Bool
    var anyAgent: Bool

    enum CodingKeys: String, CodingKey {
        case projects
        case accessKnown = "access_known"
        case anyAgent = "any_agent"
    }

    static let arguments = ["folders", "check", "--json"]

    /// The report the command printed. Anything printed before the JSON is skipped.
    static func decode(_ text: String) throws -> ProjectsCheck {
        try JSONDecoder().decode(ProjectsCheck.self, from: KnodeOutput.json(in: text))
    }

    /// The projects whose folder feeds `space`.
    func projects(in space: URL) -> [ProjectCheck] {
        let path = AgentInfo.canonicalPath(space)
        return projects.filter { project in
            project.destinations.contains { AgentInfo.canonicalPath(URL(filePath: $0.space, directoryHint: .isDirectory)) == path }
        }
    }
}

/// One project folder, once however many spaces have it.
struct ProjectCheck: Decodable, Equatable, Identifiable, Sendable {
    struct Destination: Decodable, Equatable, Sendable {
        var space: String
        var spaceName: String
        var project: String?
        var capture: Bool
        var spaceCapture: Bool

        enum CodingKeys: String, CodingKey {
            case space, project, capture
            case spaceName = "space_name"
            case spaceCapture = "space_capture"
        }
    }

    struct Agent: Decodable, Equatable, Identifiable, Sendable {
        struct Access: Decodable, Equatable, Sendable {
            var spaceName: String
            var level: GrantLevel

            enum CodingKeys: String, CodingKey {
                case level
                case spaceName = "space_name"
            }
        }

        var name: String
        var title: String
        /// What it may do in each space of the project; empty when that is not known.
        var may: [Access]
        /// Which space it uses in the project, for an agent whose settings are on this Mac.
        var check: AgentCheck?

        var id: String { name }
    }

    struct Instructions: Decodable, Equatable, Identifiable, Sendable {
        enum State: String, Decodable, Sendable {
            case missing, current, outdated, broken, unreadable, overridden
        }

        /// What to type after `knode instructions`.
        var agent: String
        var title: String
        var file: String
        var state: State

        var id: String { agent }
        var fileName: String { URL(filePath: file).lastPathComponent }

        var text: String {
            switch state {
            case .missing: String(localized: "Knode's instructions are not in \(fileName). They are optional.")
            case .current: String(localized: "\(fileName) has Knode's instructions.")
            case .outdated: String(localized: "\(fileName) has another version of Knode's instructions.")
            case .broken: String(localized: "Knode cannot tell which part of \(fileName) is its own. Repair its markers by hand.")
            case .unreadable: String(localized: "Knode cannot read \(fileName) here, or it is a link to a file outside the project, so it leaves it alone.")
            case .overridden: String(localized: "\(title) reads AGENTS.override.md here, not \(fileName).")
            }
        }
    }

    var path: String
    var local: String?
    var missing: Bool
    var destinations: [Destination]
    var agents: [Agent]
    var instructions: [Instructions]

    var id: String { path }

    /// The project's name, else its folder's.
    var title: String {
        destinations.lazy.compactMap(\.project).first ?? URL(filePath: path).lastPathComponent
    }

    /// Where its conversations go, in a sentence.
    var destinationText: String {
        let captured = destinations.filter { $0.capture && $0.spaceCapture }.map { "\u{201C}\($0.spaceName)\u{201D}" }
        guard !captured.isEmpty else {
            let names = destinations.map { "\u{201C}\($0.spaceName)\u{201D}" }.formatted(.list(type: .and))
            return String(localized: "Belongs to \(names). Its conversations are not captured.")
        }
        return String(localized: "Its conversations go to \(captured.formatted(.list(type: .and))).")
    }
}

/// The step the core offers for a problem of an agent: the person takes it, or not.
struct AgentFix: Decodable, Equatable, Sendable {
    enum Kind: String, Decodable, Sendable {
        case connect, follow, fix, grant
    }

    struct Space: Decodable, Equatable, Sendable {
        var space: String
        var name: String?

        var shown: String { name ?? URL(filePath: space).deletingPathExtension().lastPathComponent }
    }

    var kind: Kind
    /// The arguments of `knode` that do it.
    var args: [String]
    var space: Space?
    /// Whether taking it also lets the agent read and write `space`.
    var grants: Bool?
    /// What the agent may do in `space` once it is taken, or `nil` when that is not known.
    var access: GrantLevel?

    /// Whether it writes the agent's settings, which must not point at a copy of Knode that goes
    /// away (see `ConnectAgentsModel.moveFirst`).
    var writesSettings: Bool { kind != .grant }

    /// What the button says.
    func title(for agent: String) -> String {
        let space = space?.shown ?? ""
        return switch kind {
        case .connect: String(localized: "Connect \(agent)")
        case .follow: String(localized: "Let \(agent) follow the project")
        case .fix: String(localized: "Make \(agent) use \(space)")
        case .grant: String(localized: "Let \(agent) write to \(space)")
        }
    }

    /// What the button that does it says, once explained.
    var confirmTitle: String {
        kind == .grant ? String(localized: "Allow") : String(localized: "Change settings")
    }

    /// What it changes and what it does not, asked before doing it.
    func explanation(for agent: String) -> String {
        let space = space?.shown ?? ""
        return switch kind {
        case .connect: String(localized: "Adds Knode to the settings of \(agent), with a key of its own.") + " " + accessExplanation(for: agent)
        case .follow: String(localized: "Takes the fixed space out of the settings of \(agent). From then on it saves to \u{201C}\(space)\u{201D}, and in a project folder to the space of that folder when it may write there.") + " " + accessExplanation(for: agent)
        case .fix: String(localized: "\(agent) will use \u{201C}\(space)\u{201D} wherever it works.") + " " + accessExplanation(for: agent)
        case .grant: String(localized: "\(agent) will read and write all of \u{201C}\(space)\u{201D}, not only one project. You can change it in Settings > Agents.")
        }
    }

    /// What a step that writes the agent's settings does to what it may do.
    private func accessExplanation(for agent: String) -> String {
        guard let space = space?.shown else {
            return String(localized: "If it has no access to any space yet, it can read and write the space for agents.")
        }
        guard let access else {
            return String(localized: "If it has no access to any space yet, it will also read and write all of \u{201C}\(space)\u{201D}.")
        }
        if grants == true {
            return String(localized: "It will also read and write all of \u{201C}\(space)\u{201D}, which it may not do now.")
        }
        return switch access {
        case .none: String(localized: "It may not see \u{201C}\(space)\u{201D} and this does not change that: there it can read and save nothing until you allow it in Settings > Agents.")
        case .read: String(localized: "It may only read \u{201C}\(space)\u{201D} and this does not change that: it cannot save there.")
        case .write: String(localized: "What it may do in each space does not change.")
        }
    }
}

/// What `knode` printed, for the reports it prints as JSON.
enum KnodeOutput {
    /// The JSON in it, without warnings printed before.
    static func json(in text: String) -> Data {
        let lines = text.split(separator: "\n", omittingEmptySubsequences: false)
        let start = lines.firstIndex { $0.hasPrefix("{") || $0.hasPrefix("[") }
        return Data((start.map { lines[$0...].joined(separator: "\n") } ?? text).utf8)
    }

    static func message(_ error: any Error) -> String {
        if let failure = error as? KnodeCommand.Failure, !failure.output.isEmpty {
            return failure.output.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return error.localizedDescription
    }
}

extension EnvironmentValues {
    /// Runs `knode` with these arguments and returns what it printed.
    @Entry var runKnode: @MainActor @Sendable ([String]) async throws -> String = { try await KnodeCommand.runWithShellPath($0) }
}

/// The projects of one screen, with what each agent may do in them, and the steps that solve what
/// is wrong. Nothing changes until the person confirms a step.
@MainActor
@Observable
final class ProjectChecksModel {
    enum State: Equatable {
        case loading
        case loaded(ProjectsCheck)
        case failed(String)
    }

    /// The instructions of one project, shown before they are written.
    struct Preview: Equatable {
        var project: ProjectCheck.ID
        var folder: URL
        var agent: ConnectableAgent
        var text: InstructionsPreview
    }

    private(set) var state = State.loading
    private(set) var isBusy = false
    private(set) var preview: Preview?
    var errorMessage: String?

    @ObservationIgnored private let refusal: String?
    @ObservationIgnored private let run: @MainActor ([String]) async throws -> String

    /// - Parameters:
    ///   - refusal: why agents' settings must not be written from here, if so.
    ///   - run: runs `knode` with these arguments and returns what it printed.
    init(refusal: String? = nil, run: @escaping @MainActor ([String]) async throws -> String) {
        self.refusal = refusal
        self.run = run
    }

    func load() async {
        let new: State
        do {
            new = .loaded(try ProjectsCheck.decode(try await run(ProjectsCheck.arguments)))
        } catch {
            new = .failed(KnodeOutput.message(error))
        }
        // A later load, for folders that changed meanwhile, has the last word.
        if !Task.isCancelled { state = new }
    }

    /// Takes the step the core offered, then checks again.
    func apply(_ fix: AgentFix) async {
        if fix.writesSettings, let refusal {
            errorMessage = refusal
            return
        }
        await perform { _ = try await self.run(fix.args) }
    }

    /// Shows what installing or updating the instructions writes. Writes nothing.
    func showInstructions(_ agent: ConnectableAgent, in project: ProjectCheck) async {
        guard let folder = project.local.map({ URL(filePath: $0) }) else { return }
        await perform(thenLoad: false) {
            let text = try await self.run(InstructionsPreview.arguments(agent: agent, project: folder, apply: false))
            self.preview = Preview(project: project.id, folder: folder, agent: agent, text: try InstructionsPreview.decode(text))
        }
    }

    func closePreview() { preview = nil }

    /// Writes the instructions shown.
    func installInstructions() async {
        guard let preview else { return }
        await perform {
            _ = try await self.run(InstructionsPreview.arguments(agent: preview.agent, project: preview.folder, apply: true))
            self.preview = nil
        }
    }

    /// Takes Knode's block out of the file, and nothing else.
    func removeInstructions(_ agent: ConnectableAgent, in project: ProjectCheck) async {
        guard let folder = project.local else { return }
        preview = nil
        await perform {
            _ = try await self.run(InstructionsPreview.arguments(agent: agent, project: URL(filePath: folder), apply: true) + ["--remove"])
        }
    }

    private func perform(thenLoad: Bool = true, _ work: () async throws -> Void) async {
        isBusy = true
        defer { isBusy = false }
        do {
            try await work()
            errorMessage = nil
        } catch {
            errorMessage = KnodeOutput.message(error)
        }
        if thenLoad { await load() }
    }
}
