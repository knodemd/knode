import Foundation
import Testing
@testable import Knode

/// From an app that was never used to a space with agents and notes, and what each project of it
/// says of its agents.
@MainActor
@Suite final class FirstRunTests {
    /// What `knode onboard found --json` prints.
    nonisolated static let found = #"""
    [{"kind": "obsidian_vault", "name": "Notes", "path": "/tmp/ada/Notes"},
     {"kind": "obsidian_vault", "name": "Old", "path": "/tmp/ada/Old"},
     {"kind": "from_the_future", "name": "Later", "path": "/tmp/later"},
     {"kind": "claude_code_memory", "name": "Claude Code", "path": "/tmp/ada/.claude/projects", "notes": 12}]
    """#

    /// What `knode folders check --json` prints, for one project in a space Codex may not write to.
    nonisolated static let report = #"""
    {"projects": [{"path": "~/code/site", "local": "/tmp/ada/code/site", "missing": false,
      "destinations": [{"space": "/tmp/Work.knode", "space_name": "Work", "folder": "f1", "path": "~/code/site", "project": "site", "capture": true, "space_capture": true}],
      "overlaps": [],
      "agents": [
       {"name": "claude-code", "title": "Claude Code", "may": [{"space": "/tmp/Work.knode", "space_name": "Work", "level": "write"}],
        "check": {"agent": "claude-code", "name": "claude-code", "ok": true, "access": "write", "problems": [], "notes": []}},
       {"name": "codex", "title": "Codex", "may": [{"space": "/tmp/Work.knode", "space_name": "Work", "level": "none"}],
        "check": {"agent": "codex", "name": "codex", "ok": false, "access": "write", "notes": [],
         "problems": [{"code": "wrong_space", "message": "codex follows the folder it works in, but may not write to \"Work\".",
          "fix": {"kind": "grant", "args": ["agents", "grant", "codex", "/tmp/Work.knode", "write"], "space": {"space": "/tmp/Work.knode", "name": "Work"}}}]}},
       {"name": "claude-ai", "title": "claude-ai", "may": [{"space": "/tmp/Work.knode", "space_name": "Work", "level": "read"}], "check": null}],
      "instructions": [
       {"agent": "claude-code", "title": "Claude Code", "file": "/tmp/ada/code/site/CLAUDE.md", "state": "current"},
       {"agent": "codex", "title": "Codex", "file": "/tmp/ada/code/site/AGENTS.md", "state": "missing"}]}],
     "access_known": true, "any_agent": true}
    """#

    let folder: URL
    let defaults: UserDefaults
    let suite = "KnodeTests-\(UUID().uuidString)"

    init() throws {
        folder = FileManager.default.temporaryDirectory.appending(path: "KnodeTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        defaults = try #require(UserDefaults(suiteName: suite))
    }

    deinit {
        try? FileManager.default.removeItem(at: folder)
        UserDefaults.removeTestSuite(suite)
    }

    func makeModel(settings: MemoryKnodeSettings) -> AppModel {
        AppModel(store: PreviewSpaceStore(seedExamples: false), library: SpaceLibrary(defaults: defaults), settings: settings,
                 searchDelay: .zero, saveDelay: .seconds(60))
    }

    /// Runs commands from a script: what each prints, or the error it fails with.
    @MainActor final class Script {
        var calls: [[String]] = []
        var answers: [String: String] = [:]
        var failure: String?

        func run(_ arguments: [String]) async throws -> String {
            calls.append(arguments)
            if let failure { throw KnodeCommand.Failure(arguments: arguments, status: 1, output: failure) }
            return answers[arguments[0]] ?? ""
        }
    }

    // MARK: The journey

    @Test func fromNothingToASpaceWithAgentsAndNotes() async throws {
        let settings = MemoryKnodeSettings(spacesFolder: folder)
        let model = makeModel(settings: settings)
        model.sheet = .onboarding
        #expect(model.sidebarSpaces.isEmpty)
        #expect(model.defaultSpaceURL == nil)

        // The first space, with Get started still open, and the one for agents.
        let space = try #require(await model.createFirstSpace(named: "Memory"))
        #expect(space.lastPathComponent == "Memory.knode")
        #expect(model.sheet == .onboarding)
        #expect(model.defaultSpaceURL?.isSameSpace(as: space) == true)

        // The agents found on this Mac, in one step, following the default space.
        let knode = ConnectAgentsModelTests.FakeKnode(ConnectAgentsModelTests.everyAgent)
        let agents = ConnectAgentsModel { try await knode.run($0) }
        await agents.load()
        await agents.connectAllDetected(space: space, defaultSpace: model.defaultSpaceURL)
        #expect(agents.detectedNotConnected.isEmpty)
        #expect(agents.connectedNow == ["codex", "cursor"])
        #expect(knode.calls.contains(["connect", "codex", "--detected"]))

        // The notes on this Mac: vaults for the guided import, and the memory once there is a space.
        let found = try FoundNotes.decodeList(Self.found)
        let vaults = FoundNotes.vaults(found, notIn: [])
        #expect(vaults.map(\.name) == ["Notes", "Old"])
        #expect(FoundNotes.vaults(found, notIn: [vaults[0].url]).map(\.name) == ["Old"])
        #expect(FoundNotes.memory(found)?.notes == 12)

        // Closing Get started goes on to Connect your things.
        #expect(AppModel.shouldOfferConnectSources(after: .onboarding, now: nil, offered: false, hasSpace: !model.sidebarSpaces.isEmpty))
    }

    @Test func aFirstSpaceThatCannotBeCreatedIsNotReturned() async {
        let model = makeModel(settings: MemoryKnodeSettings(spacesFolder: folder))
        #expect(await model.createFirstSpace(named: "  ") == nil)
        #expect(model.errorMessage != nil)
        #expect(model.defaultSpaceURL == nil)
    }

    /// The only space is on a disk that is not connected: it stays the one for agents, and Get
    /// started does not offer a first one.
    @Test func aSpaceThatIsAwayIsNotReplaced() async throws {
        let away = folder.appending(path: "away/Main.knode", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: away, withIntermediateDirectories: true)
        let settings = MemoryKnodeSettings(spacesFolder: folder)
        let model = makeModel(settings: settings)
        await model.createSpace(at: away)
        model.setDefaultSpace(away)
        try FileManager.default.removeItem(at: away)

        let later = makeModel(settings: settings)
        #expect(later.usableSpaces.isEmpty)
        #expect(later.awaySpaces.map(\.isDefault) == [true])
        _ = await later.createFirstSpace(named: "Memory")
        #expect(later.defaultSpaceURL?.isSameSpace(as: away) == true)
    }

    // MARK: What a step does to the access

    @Test func aStepNeverGivesAccessWithoutSayingIt() throws {
        func step(_ kind: String, _ rest: String) throws -> String {
            let json = #"{"kind": "\#(kind)", "args": [], "space": {"space": "/tmp/Main.knode", "name": "Main"}\#(rest)}"#
            return try JSONDecoder().decode(AgentFix.self, from: Data(json.utf8)).explanation(for: "Codex")
        }
        for kind in ["follow", "fix", "connect"] {
            #expect(try step(kind, #", "grants": true, "access": "write""#).contains("It will also read and write all of"))
            #expect(try step(kind, #", "grants": false, "access": "none""#).contains("It may not see"))
            #expect(try step(kind, #", "grants": false, "access": "read""#).contains("It may only read"))
            #expect(try step(kind, #", "grants": false, "access": "write""#).contains("does not change"))
            // Knode Service did not say, or a knode that does not tell.
            #expect(try step(kind, "").contains("If it has no access to any space yet"))
        }
    }

    @Test func theCheckOfAnAgentTakesTheStepThenChecksAgain() async throws {
        let script = Script()
        script.answers = ["connect": #"""
        {"agent": "codex", "name": "codex", "ok": false, "notes": [], "problems": [{"code": "no_access", "message": "codex may not see it.",
          "fix": {"kind": "grant", "args": ["agents", "grant", "codex", "/tmp/Work.knode", "write"], "space": {"space": "/tmp/Work.knode", "name": "Work"}, "grants": true, "access": "write"}}]}
        """#]
        let checks = AgentChecks(refusal: "Move Knode first.") { try await script.run($0) }
        await checks.check("codex", project: URL(filePath: "/tmp/site"))
        guard case .checked(let check) = checks.results["codex"] else { Issue.record("not checked"); return }
        let first = script.calls
        let fix = try #require(check.problems.first?.fix)
        await checks.apply(fix, for: "codex")
        #expect(script.calls == first + [fix.args] + first)
        #expect(checks.errors["codex"] == nil)

        // Settings are not written from a copy that goes away, and a failure is said.
        await checks.apply(AgentFix(kind: .connect, args: ["connect", "codex"]), for: "codex")
        #expect(checks.errors["codex"] == "Move Knode first.")
        #expect(script.calls.count == 3)
        script.failure = "error: no agent named codex\n"
        await checks.apply(fix, for: "codex")
        #expect(checks.errors["codex"] == "error: no agent named codex")
    }

    @Test func importingTheMemorySaysWhatItDid() throws {
        #expect(MemoryImport.arguments(into: URL(filePath: "/tmp/Work.knode")).starts(with: ["--space", "/tmp/Work.knode", "import"]))
        let some = try MemoryImport.decode("warning: x\n{\"created\": 2, \"updated\": 1, \"unchanged\": 4, \"edited\": 0}")
        #expect(some.text.contains("3"))
        let none = try MemoryImport.decode(#"{"created": 0, "updated": 0, "unchanged": 4, "edited": 1}"#)
        #expect(none.text != some.text)
    }

    // MARK: Projects and agents

    @Test func aProjectShowsItsSpaceItsAgentsAndTheStepThatHelps() async throws {
        let script = Script()
        script.answers = ["folders": Self.report]
        let model = ProjectChecksModel { try await script.run($0) }
        await model.load()
        guard case .loaded(let report) = model.state else { Issue.record("not loaded: \(model.state)"); return }
        #expect(report.projects(in: URL(filePath: "/tmp/Other.knode")).isEmpty)
        let project = try #require(report.projects(in: URL(filePath: "/tmp/Work.knode")).first)
        #expect(project.title == "site")
        #expect(project.destinationText.contains("Work"))
        #expect(project.agents.map { $0.may.first?.level } == [.write, GrantLevel.none, .read])
        #expect(project.agents[0].check?.ok == true)
        #expect(project.agents[2].check == nil)
        #expect(project.instructions.map(\.state) == [.current, .missing])

        // Nothing was changed by looking; the step runs what the core said, then checks again.
        #expect(script.calls == [ProjectsCheck.arguments])
        let fix = try #require(project.agents[1].check?.problems.first?.fix)
        #expect(!fix.writesSettings)
        #expect(fix.title(for: "Codex").contains("Work"))
        #expect(fix.explanation(for: "Codex").contains("not only one project"))
        await model.apply(fix)
        #expect(script.calls == [ProjectsCheck.arguments, ["agents", "grant", "codex", "/tmp/Work.knode", "write"], ProjectsCheck.arguments])
    }

    @Test func conversationsThatAreNotCapturedAreNotSaidToGoAnywhere() throws {
        let off = Self.report.replacing("\"space_capture\": true", with: "\"space_capture\": false")
        let project = try #require(try ProjectsCheck.decode(off).projects.first)
        #expect(project.destinationText.contains("not captured"))
    }

    @Test func settingsAreNotWrittenFromACopyThatGoesAway() async {
        let script = Script()
        let model = ProjectChecksModel(refusal: "Move Knode first.") { try await script.run($0) }
        await model.apply(AgentFix(kind: .follow, args: ["--space", "/tmp/Work.knode", "connect", "codex"]))
        #expect(model.errorMessage == "Move Knode first.")
        #expect(script.calls.isEmpty)
    }

    @Test func aStepThatFailsSaysWhyAndKeepsTheScreen() async {
        let script = Script()
        script.failure = "error: Knode Service could not start\n"
        let model = ProjectChecksModel { try await script.run($0) }
        await model.apply(AgentFix(kind: .grant, args: ["agents", "grant"]))
        #expect(model.errorMessage == "error: Knode Service could not start")
        #expect(model.state == .failed("error: Knode Service could not start"))
    }

    @Test func instructionsAreShownBeforeTheyAreWritten() async throws {
        let script = Script()
        script.answers = [
            "folders": Self.report,
            "instructions": #"{"file": "/tmp/ada/code/site/AGENTS.md", "exists": false, "up_to_date": false, "block": "b", "current": "", "proposed": "b", "applied": false, "backup": null, "loading": "l"}"#,
        ]
        let model = ProjectChecksModel { try await script.run($0) }
        let project = try #require(try ProjectsCheck.decode(Self.report).projects.first)
        await model.installInstructions()
        #expect(script.calls.isEmpty)

        await model.showInstructions(.codex, in: project)
        #expect(model.preview?.project == project.id)
        #expect(script.calls.last?.contains("--apply") == false)
        await model.installInstructions()
        #expect(model.preview == nil)
        #expect(script.calls.contains { $0.starts(with: ["instructions", "codex"]) && $0.contains("--apply") && !$0.contains("--remove") })

        await model.removeInstructions(.claudeCode, in: project)
        #expect(script.calls.contains { $0.starts(with: ["instructions", "claude-code"]) && $0.contains("--apply") && $0.contains("--remove") })
    }

    /// The core this app comes with prints what the app reads.
    @Test func theBundledCommandAnswers() async throws {
        let executable = Bundle.main.bundleURL.appending(path: "Contents/Helpers/knode")
        let project = folder.appending(path: "home/code/site", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        func path(_ name: String) -> String { folder.appending(path: name).path(percentEncoded: false) }
        // A home with a path too long for the socket of Knode Service, so none is started.
        let long = path("knode-home-" + String(repeating: "x", count: 100))
        let command = KnodeCommand(executable: executable, environment: [
            "HOME": path("home"), "KNODE_HOME": long, "KNODE_SPACES_DIR": path("spaces"), "KNODE_EMBEDDINGS": "off",
            "CODEX_HOME": path("codex"), "CLAUDE_CONFIG_DIR": path("claude"), "XDG_CONFIG_HOME": path("config"), "PATH": "/usr/bin:/bin",
        ])
        _ = try await command.run(["init", "Work"])
        _ = try await command.run(["folders", "add", project.path(percentEncoded: false)])
        let report = try ProjectsCheck.decode(try await command.run(ProjectsCheck.arguments))
        #expect(report.projects.map(\.title) == ["site"])
        #expect(!report.accessKnown)
        #expect(!report.anyAgent)
        #expect(try FoundNotes.decodeList(try await command.run(FoundNotes.arguments)).isEmpty)
    }
}
