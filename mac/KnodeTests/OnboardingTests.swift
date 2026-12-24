import Foundation
import SwiftUI
import Testing
@testable import Knode

@MainActor
struct OnboardingTests {
    @Test func plansWithOneFolderAndWithSeveralSurviveTheRoundTrip() throws {
        let old = #"{"version":1,"mode":"vault","source":"/tmp/Notes","groups":[],"documents":[],"files":[],"warnings":[]}"#
        let one = try JSONDecoder().decode(ImportPlan.self, from: Data(old.utf8))
        #expect(one.folders.map(\.lastPathComponent) == ["Notes"])
        let new = #"{"version":2,"mode":"vault","mounts":{"Notes":"/tmp/Notes","app":"/tmp/code/app"},"groups":[],"documents":[],"files":[],"warnings":[]}"#
        let several = try JSONDecoder().decode(ImportPlan.self, from: Data(new.utf8))
        #expect(several.source == nil)
        #expect(several.folders.count == 2)
        #expect(try JSONDecoder().decode(ImportPlan.self, from: JSONEncoder().encode(several)) == several)
        #expect(several.reads(URL(filePath: "/tmp/code/app/docs")))
        #expect(!several.reads(URL(filePath: "/tmp/code/application")))
        #expect(!several.reads(URL(filePath: "/tmp/code")))
    }

    @Test func aFolderIsNotBroughtInTwice() {
        let notes = URL(filePath: "/tmp/ada/Notes"), app = URL(filePath: "/tmp/ada/code/app")
        let both = ImportPlan.adding(app, to: ImportPlan.adding(notes, to: []))
        #expect(both == [notes, app])
        #expect(ImportPlan.adding(notes.appending(path: "Trips"), to: both) == both)
        #expect(ImportPlan.adding(notes, to: both) == both)
        let home = URL(filePath: "/tmp/ada")
        #expect(ImportPlan.adding(home, to: both) == [home])
        #expect(ImportPlan.arguments(for: both).filter { $0 == "--source" }.count == 2)
    }

    @Test func destinationsSayWhereConversationsGo() throws {
        let destinations = try Self.destinations()
        #expect(destinations.map(\.isAmbiguous) == [false, true, false, false])
        #expect(destinations[0].text == "Not a project folder of any space.")
        #expect(destinations[1].text.contains("\u{201C}Work\u{201D} and \u{201C}Home\u{201D}"))
        #expect(destinations[2].text.contains("keep going there"))
        #expect(destinations[3].text.contains("capture off"))
    }

    @Test func theInstructionsPreviewSaysWhatChanges() throws {
        #expect(InstructionsPreview.arguments(agent: .codex, project: URL(filePath: "/tmp/app"), apply: false).last == "--json")
        #expect(InstructionsPreview.arguments(agent: .claudeCode, project: URL(filePath: "/tmp/app"), apply: true).last == "--apply")
        var preview = Self.preview
        #expect(preview.change.contains("The 3 lines it has stay"))
        preview.current = "<!-- knode:workflow:start -->"
        #expect(preview.change.contains("Replaces the text Knode wrote"))
        preview.exists = false
        #expect(preview.change.contains("Creates AGENTS.md"))
        preview.upToDate = true
        #expect(preview.change.contains("already has"))
    }

    /// The core this app comes with, end to end: preview, install, install again.
    @Test func theBundledCommandPreviewsAndInstalls() async throws {
        let command = Bundle.main.bundleURL.appending(path: "Contents/Helpers/knode")
        try #require(FileManager.default.isExecutableFile(atPath: command.path(percentEncoded: false)))
        let home = FileManager.default.temporaryDirectory.appending(path: "knode-onboarding-\(UUID().uuidString)")
        let project = home.appending(path: "app")
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: home) }
        let file = project.appending(path: "AGENTS.md")
        try "# Rules\nRun the tests.".write(to: file, atomically: true, encoding: .utf8)
        let knode = KnodeCommand(executable: command, environment: ["KNODE_HOME": home.path(percentEncoded: false), "HOME": home.path(percentEncoded: false), "KNODE_EMBEDDINGS": "off"])
        func run(apply: Bool) async throws -> InstructionsPreview {
            try InstructionsPreview.decode(await knode.run(InstructionsPreview.arguments(agent: .codex, project: project, apply: apply)))
        }
        let preview = try await run(apply: false)
        #expect(!preview.applied && !preview.upToDate)
        #expect(try String(contentsOf: file, encoding: .utf8) == "# Rules\nRun the tests.")
        let installed = try await run(apply: true)
        #expect(installed.applied && installed.backup != nil)
        #expect(try String(contentsOf: file, encoding: .utf8) == preview.proposed)
        #expect(try await run(apply: true).upToDate)
    }

    @Test func addingAFolderAsksForItsOverlapsFirst() {
        let arguments = SpaceFoldersModel.overlapArguments(adding: URL(filePath: "/tmp/app"), to: URL(filePath: "/tmp/Work.knode"), capture: true)
        #expect(arguments == ["--space", "/tmp/Work.knode", "folders", "overlaps", "--adding", "/tmp/app", "--json"])
        let without = SpaceFoldersModel.overlapArguments(adding: URL(filePath: "/tmp/app"), to: URL(filePath: "/tmp/Work.knode"), capture: false)
        #expect(without == arguments + ["--no-capture"])
    }

    @Test func rendersTheNewScreens() throws {
        let overlap = #"[{"kind":"same","message":"~/code/app is a project folder of both \"Home\" and \"Work\": its conversations are captured into both.","outer":{"space":"/tmp/Home.knode","space_name":"Home","folder":"","path":"~/code/app"},"inner":{"space":"/tmp/Work.knode","space_name":"Work","folder":"1","path":"~/code/app"}}]"#
        let found = try JSONDecoder().decode([FolderOverlap].self, from: Data(overlap.utf8))
        let destinations = try Self.destinations()
        try Screens.render("onboarding-parts", width: 720, height: 900) {
            VStack(alignment: .leading, spacing: 20) {
                SourceFoldersField(sources: .constant([URL(filePath: "/tmp/ada/Notes"), URL(filePath: "/tmp/ada/code/app")]), empty: "", title: "", message: "")
                ProjectDestinationsView(destinations: destinations, spaceName: "Imported memory")
                InstructionsPreviewView(preview: Self.preview)
                FolderOverlapsView(overlaps: .success(found), spaceName: "Home")
                FolderOverlapsView(overlaps: .success([]), spaceName: "Home")
                Spacer()
            }
            .padding(24)
        }
        try Screens.render("add-project", width: 600, height: 520) {
            AddProjectSheet(project: PendingProject(url: URL(filePath: "/tmp/ada/code/app"), spaceName: "Home", spaceCaptureEnabled: true, overlaps: { _ in found }, add: { _ in }), close: {})
        }
    }

    private static func destinations() throws -> [ProjectDestination] {
        let json = #"""
        [{"project":"Trips","folder":"/tmp/ada/Notes/Trips","mapped":[]},
         {"project":"app","folder":"/tmp/ada/code/app","mapped":[
           {"space":"/tmp/Work.knode","space_name":"Work","folder":"1","path":"~/code/app","capture":true,"space_capture":true},
           {"space":"/tmp/Home.knode","space_name":"Home","folder":"2","path":"~/code","capture":true,"space_capture":true}]},
         {"project":"site","folder":"/tmp/ada/code/site","mapped":[
           {"space":"/tmp/Work.knode","space_name":"Work","folder":"3","path":"~/code/site","capture":true,"space_capture":true}]},
         {"project":"old","folder":"/tmp/ada/code/old","mapped":[
           {"space":"/tmp/Work.knode","space_name":"Work","folder":"4","path":"~/code/old","capture":true,"space_capture":false}]}]
        """#
        return try JSONDecoder().decode([ProjectDestination].self, from: Data(json.utf8))
    }

    private static let preview = InstructionsPreview(
        file: "/tmp/ada/code/app/AGENTS.md", exists: true, upToDate: false,
        block: "<!-- knode:workflow:start -->\n## Knode memory workflow (v1)\n\nSearch Knode before asking about earlier work.\n<!-- knode:workflow:end -->\n",
        current: "# Rules\n\nRun the tests.", proposed: "", applied: false, backup: nil,
        loading: "Codex reads AGENTS.md when a session starts."
    )
}
