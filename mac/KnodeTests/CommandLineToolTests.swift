import Foundation
import Synchronization
import Testing
@testable import Knode

/// The decisions behind installing the `knode` command, against a file system in memory.
@Suite struct CommandLineToolTests {
    /// Files, folders and symbolic links in memory.
    final class MemoryFileSystem: FileSystem {
        struct State {
            var executables: Set<String> = []
            var writableFolders: Set<String> = []
            var links: [String: String] = [:]
        }

        let state: Mutex<State>

        init(executables: Set<String> = [], writableFolders: Set<String> = [], links: [String: String] = [:]) {
            state = Mutex(State(executables: executables, writableFolders: writableFolders, links: links))
        }

        func isExecutableFile(at url: URL) -> Bool {
            state.withLock { $0.executables.contains(resolve(url.path, in: $0)) }
        }

        func isWritableDirectory(at url: URL) -> Bool {
            state.withLock { $0.writableFolders.contains(url.path) }
        }

        func destinationOfSymbolicLink(at url: URL) -> URL? {
            state.withLock { $0.links[url.path].map { URL(filePath: $0) } }
        }

        func resolvingSymbolicLinks(_ url: URL) -> URL {
            URL(filePath: state.withLock { resolve(url.path, in: $0) })
        }

        func createSymbolicLink(at url: URL, pointingTo destination: URL) throws {
            state.withLock { $0.links[url.path] = destination.path }
        }

        func removeItem(at url: URL) throws {
            state.withLock { $0.links[url.path] = nil }
        }

        private func resolve(_ path: String, in state: State) -> String {
            var path = path
            while let next = state.links[path] { path = next }
            return path
        }
    }

    static let app = "/Applications/Knode.app/Contents/Helpers/knode"
    static let directories = CommandLineTool.searchDirectories(path: "/usr/bin:/bin", userHome: URL(filePath: "/Users/ada"))

    func tool(_ fileSystem: MemoryFileSystem) -> CommandLineTool {
        CommandLineTool(bundledBinary: URL(filePath: Self.app), searchDirectories: Self.directories, fileSystem: fileSystem)
    }

    @Test func searchesTheUsualFoldersThenThePath() {
        #expect(Self.directories.map(\.path) == [
            "/opt/homebrew/bin", "/usr/local/bin", "/Users/ada/.local/bin", "/Users/ada/.cargo/bin", "/usr/bin", "/bin",
        ])
    }

    @Test func linksInUsrLocalBinWhenItIsWritable() {
        let fileSystem = MemoryFileSystem(executables: [Self.app], writableFolders: ["/usr/local/bin", "/opt/homebrew/bin"])
        #expect(tool(fileSystem).status() == .notInstalled)
        #expect(tool(fileSystem).installPlan() == .link(URL(filePath: "/usr/local/bin/knode"), needsAdministrator: false))
    }

    @Test func linksInHomebrewBinWhenOnlyThatIsWritable() {
        let fileSystem = MemoryFileSystem(executables: [Self.app], writableFolders: ["/opt/homebrew/bin"])
        #expect(tool(fileSystem).installPlan() == .link(URL(filePath: "/opt/homebrew/bin/knode"), needsAdministrator: false))
    }

    @Test func asksForAnAdministratorWhenNothingIsWritable() {
        let fileSystem = MemoryFileSystem(executables: [Self.app])
        #expect(tool(fileSystem).installPlan() == .link(URL(filePath: "/usr/local/bin/knode"), needsAdministrator: true))
    }

    @Test func usesKnodeFromHomebrew() {
        let cellar = "/opt/homebrew/Cellar/knode/0.1.0/bin/knode"
        let fileSystem = MemoryFileSystem(
            executables: [Self.app, cellar],
            writableFolders: ["/opt/homebrew/bin"],
            links: ["/opt/homebrew/bin/knode": cellar]
        )
        let homebrew = URL(filePath: "/opt/homebrew/bin/knode")
        #expect(tool(fileSystem).status() == .external(homebrew, homebrew: true))
        #expect(tool(fileSystem).installPlan() == .useExisting(homebrew, homebrew: true))
        #expect(tool(fileSystem).executable() == homebrew)
    }

    @Test func usesAKnodeInstalledAnotherWay() {
        let fileSystem = MemoryFileSystem(executables: [Self.app, "/Users/ada/.local/bin/knode"], writableFolders: ["/usr/local/bin"])
        let installed = URL(filePath: "/Users/ada/.local/bin/knode")
        #expect(tool(fileSystem).installPlan() == .useExisting(installed, homebrew: false))
    }

    @Test func knowsItsOwnLink() {
        let fileSystem = MemoryFileSystem(executables: [Self.app], writableFolders: ["/usr/local/bin"], links: ["/usr/local/bin/knode": Self.app])
        let link = URL(filePath: "/usr/local/bin/knode")
        #expect(tool(fileSystem).installPlan() == .alreadyInstalled(link))
        #expect(tool(fileSystem).executable() == link)
    }

    @Test func replacesALinkToAKnodeAppThatMoved() {
        let fileSystem = MemoryFileSystem(
            executables: [Self.app],
            links: ["/usr/local/bin/knode": "/Users/ada/Downloads/Knode.app/Contents/Helpers/knode"]
        )
        #expect(tool(fileSystem).status() == .staleLink(URL(filePath: "/usr/local/bin/knode")))
        #expect(tool(fileSystem).installPlan() == .link(URL(filePath: "/usr/local/bin/knode"), needsAdministrator: true))
        #expect(tool(fileSystem).executable() == URL(filePath: Self.app))
    }

    @Test func usesTheBundledCommandWhenNoneIsInstalled() {
        let fileSystem = MemoryFileSystem(executables: [Self.app])
        #expect(tool(fileSystem).executable() == URL(filePath: Self.app))
    }

    @Test func uninstallsOnlyTheLinkItMade() {
        let link = URL(filePath: "/usr/local/bin/knode")
        let fileSystem = MemoryFileSystem(executables: [Self.app], writableFolders: ["/usr/local/bin"], links: [link.path: Self.app])
        #expect(tool(fileSystem).uninstallPlan(installedLink: link) == .remove(link, needsAdministrator: false))
        // A link it never made, or one that now points elsewhere, stays.
        #expect(tool(fileSystem).uninstallPlan(installedLink: nil) == .nothing)
        try? fileSystem.createSymbolicLink(at: link, pointingTo: URL(filePath: "/opt/homebrew/Cellar/knode/0.1.0/bin/knode"))
        #expect(tool(fileSystem).uninstallPlan(installedLink: link) == .nothing)
    }

    @Test func uninstallNeedsAnAdministratorWhenTheFolderIsNotWritable() {
        let link = URL(filePath: "/usr/local/bin/knode")
        let fileSystem = MemoryFileSystem(executables: [Self.app], links: [link.path: Self.app])
        #expect(tool(fileSystem).uninstallPlan(installedLink: link) == .remove(link, needsAdministrator: true))
    }

    @Test func recognisesTheCommandInsideAKnodeApp() {
        #expect(CommandLineTool.isInsideKnodeApp(URL(filePath: Self.app)))
        #expect(CommandLineTool.isInsideKnodeApp(URL(filePath: "/tmp/Build/Knode Dev.app/Contents/Helpers/knode")))
        #expect(!CommandLineTool.isInsideKnodeApp(URL(filePath: "/opt/homebrew/bin/knode")))
        #expect(!CommandLineTool.isInsideKnodeApp(URL(filePath: "/Contents/Helpers/knode")))
    }

    @Test func quotesPathsForTheShellAndAppleScript() {
        #expect(CommandLineToolInstaller.quoted(URL(filePath: "/Applications/Ada's Knode.app")) == "'/Applications/Ada'\\''s Knode.app'")
        #expect(CommandLineToolInstaller.appleScriptEscaped(#"ln "a\b""#) == #"ln \"a\\b\""#)
    }

    /// The app that runs these tests must not open the spaces of whoever runs them.
    @Test func testsNeverUseTheHomeOfThePerson() {
        let own = KnodeHome.resolve(environment: [:], userHome: .homeDirectory)
        #expect(KnodeHome.current != own)
        #expect(CoreKnodeSettings().spacesFolder.standardizedFileURL.path != NSHomeDirectory() + "/Knode")
        #expect((try? CoreKnodeSettings().defaultSpace()) == .some(nil))
        #expect(CoreKnodeSettings().spacesInFolder().isEmpty)
    }

    @Test func knodeHomeFollowsTheEnvironment() {
        let home = URL(filePath: "/Users/ada", directoryHint: .isDirectory)
        #expect(KnodeHome.resolve(environment: ["KNODE_HOME": "/tmp/kh"], userHome: home).socketURL.path == "/tmp/kh/service.sock")
        #expect(KnodeHome.resolve(environment: [:], userHome: home).socketURL.path == "/Users/ada/Library/Application Support/Knode/service.sock")
    }

    @Test func namesTheOtherCopyAStaleLinkRuns() {
        let link = URL(filePath: "/usr/local/bin/knode")
        let other = "/Users/ada/Downloads/Knode.app/Contents/Helpers/knode"
        let fileSystem = MemoryFileSystem(executables: [Self.app], links: [link.path: other])
        #expect(tool(fileSystem).staleLinkDestination(link) == URL(filePath: other))
        #expect(CommandLineTool.app(containing: URL(filePath: other)) == URL(filePath: "/Users/ada/Downloads/Knode.app"))
        #expect(CommandLineTool.app(containing: URL(filePath: "/opt/homebrew/bin/knode")) == nil)
    }

    @Test func offersToMoveTheAppUnlessItIsInApplications() {
        let home = URL(filePath: "/Users/ada", directoryHint: .isDirectory)
        func location(_ path: String) -> ApplicationLocation {
            ApplicationLocation(bundle: URL(filePath: path, directoryHint: .isDirectory), home: home)
        }
        #expect(location("/Applications/Knode.app") == .installed)
        #expect(location("/Users/ada/Applications/Knode.app") == .installed)
        #expect(location("/Volumes/Knode/Knode.app") == .diskImage)
        #expect(location("/private/var/folders/x/AppTranslocation/1234/d/Knode.app") == .translocated)
        #expect(location("/Users/ada/Downloads/Knode.app") == .elsewhere)
        #expect(location("/Users/ada/Projects/knode/mac/build/Release/Knode.app") == .elsewhere)
        // A folder whose name only starts like Applications is not Applications.
        #expect(location("/Applications Old/Knode.app") == .elsewhere)
        #expect(!location("/Applications/Knode.app").shouldOfferMove)
        #expect(location("/Volumes/Knode/Knode.app").shouldOfferMove)
        // A disk image and a translocated copy are copied, never removed.
        #expect(location("/Users/ada/Downloads/Knode.app").removesOriginal)
        #expect(!location("/Volumes/Knode/Knode.app").removesOriginal)
        #expect(!location("/private/var/folders/x/AppTranslocation/1234/d/Knode.app").removesOriginal)
    }

    @Test func replacingACopyInApplicationsSaysSoWithBothVersions() {
        #expect(ApplicationMover.replacementNote(existing: "0.2.0", this: "0.1.0")
            == "The copy of Knode already in Applications (version 0.2.0) will be moved to the Trash "
            + "and replaced by this one (version 0.1.0).")
        #expect(ApplicationMover.replacementNote(existing: nil, this: nil)
            == "The copy of Knode already in Applications will be moved to the Trash and replaced by this one.")
    }

    /// An installer whose `knode` is installed already (with Homebrew), so the first run asks
    /// nothing and the command is ready at once.
    @MainActor func installer(_ suite: String) throws -> (CommandLineToolInstaller, UserDefaults) {
        let defaults = try #require(UserDefaults(suiteName: suite))
        defaults.removePersistentDomain(forName: suite)
        let fileSystem = MemoryFileSystem(executables: ["/opt/homebrew/bin/knode", Self.app])
        return (CommandLineToolInstaller(tool: tool(fileSystem), defaults: defaults), defaults)
    }

    @MainActor @Test func readyOnTheFirstRunBeforeAnyoneAsksRunsOnceWhenAsked() async throws {
        let suite = "KnodeTests.firstRunReadyFirst.\(UUID().uuidString)"
        let (installer, defaults) = try installer(suite)
        defer { defaults.removePersistentDomain(forName: suite) }
        await installer.offerOnFirstRun()

        var runs = 0
        installer.whenReadyOnFirstRun { runs += 1 }
        #expect(runs == 1)
        installer.whenReadyOnFirstRun { runs += 1 }
        #expect(runs == 1)
    }

    @MainActor @Test func askingBeforeTheCommandIsReadyRunsOnceItIs() async throws {
        let suite = "KnodeTests.firstRunAskFirst.\(UUID().uuidString)"
        let (installer, defaults) = try installer(suite)
        defer { defaults.removePersistentDomain(forName: suite) }
        var runs = 0
        installer.whenReadyOnFirstRun { runs += 1 }
        #expect(runs == 0)

        await installer.offerOnFirstRun()
        #expect(runs == 1)
        await installer.offerOnFirstRun()
        await installer.offerOnLaunch()
        #expect(runs == 1)
    }

    @MainActor @Test func aLaterRunNeverGoesOnToConnectYourAgents() async throws {
        let suite = "KnodeTests.laterRun.\(UUID().uuidString)"
        let (installer, defaults) = try installer(suite)
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set(true, forKey: CommandLineToolInstaller.offeredKey)
        var runs = 0
        installer.whenReadyOnFirstRun { runs += 1 }
        await installer.offerOnLaunch()
        #expect(runs == 0)
    }

    // MARK: The environment knode connect runs in

    @Test func knodeConnectGetsTheShellPathAndAgentFolders() {
        let home = URL(filePath: "/Users/ada", directoryHint: .isDirectory)
        let environment = KnodeCommand.withShellPath(
            shell: ["PATH": "/Users/ada/.npm/bin:/usr/bin", "CLAUDE_CONFIG_DIR": "/Users/ada/.claude-work", "CODEX_HOME": "/Users/ada/.codex-work", "COPILOT_HOME": "", "EDITOR": "vim"],
            process: ["PATH": "/usr/bin:/bin", "HOME": "/Users/ada", "CODEX_HOME": "/Users/ada/.codex"],
            userHome: home
        )
        #expect(environment["PATH"] == "/opt/homebrew/bin:/usr/local/bin:/Users/ada/.local/bin:/Users/ada/.cargo/bin:/Users/ada/.npm/bin:/usr/bin:/bin")
        #expect(environment["CLAUDE_CONFIG_DIR"] == "/Users/ada/.claude-work")
        // The shell's value wins: it is the folder the person's sessions read.
        #expect(environment["CODEX_HOME"] == "/Users/ada/.codex-work")
        // Empty is not set, and only the variables knode connect reads are taken.
        #expect(environment["COPILOT_HOME"] == nil)
        #expect(environment["EDITOR"] == nil)
        #expect(environment["HOME"] == "/Users/ada")

        let bare = KnodeCommand.withShellPath(shell: [:], process: ["PATH": "/usr/bin"], userHome: home)
        #expect(bare["PATH"] == "/opt/homebrew/bin:/usr/local/bin:/Users/ada/.local/bin:/Users/ada/.cargo/bin:/usr/bin")
        #expect(bare["CLAUDE_CONFIG_DIR"] == nil)
    }

    /// A fake login shell: prints a greeting as startup files do, sets the variables, then runs
    /// the command it is given.
    func fakeShell(_ body: String) throws -> URL {
        let folder = FileManager.default.temporaryDirectory.appending(path: "knode-shell-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let shell = folder.appending(path: "shell")
        try "#!/bin/sh\n\(body)\n".write(to: shell, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: shell.path(percentEncoded: false))
        return shell
    }

    @Test func readsTheLoginShellsVariablesPastWhatItPrints() async throws {
        let shell = try fakeShell("""
        echo "Welcome back"
        export CLAUDE_CONFIG_DIR=/Users/ada/.claude-work CODEX_HOME='/Users/ada/My Codex' PATH="/Users/ada/.npm/bin:$PATH" SECRET=no
        [ "$1 $2 $3" = "-l -i -c" ] || exit 1
        exec /bin/sh -c "$4"
        """)
        defer { try? FileManager.default.removeItem(at: shell.deletingLastPathComponent()) }
        let values = await ShellEnvironment.read(shell: shell)
        #expect(values["CLAUDE_CONFIG_DIR"] == "/Users/ada/.claude-work")
        #expect(values["CODEX_HOME"] == "/Users/ada/My Codex")
        #expect(values["PATH"]?.hasPrefix("/Users/ada/.npm/bin:") == true)
        #expect(values["SECRET"] == nil)
    }

    @Test func aShellThatHangsOrFailsGivesNothing() async throws {
        let hangs = try fakeShell("sleep 30")
        defer { try? FileManager.default.removeItem(at: hangs.deletingLastPathComponent()) }
        #expect(await ShellEnvironment.read(shell: hangs, timeout: .milliseconds(300)).isEmpty)
        #expect(await ShellEnvironment.read(shell: URL(filePath: "/nonexistent/shell")).isEmpty)
        #expect(ShellEnvironment.parse("no markers here").isEmpty)
        #expect(ShellEnvironment.loginShell(environment: ["SHELL": "/opt/homebrew/bin/fish"]) == URL(filePath: "/opt/homebrew/bin/fish"))
        #expect(ShellEnvironment.loginShell(environment: [:]) == URL(filePath: "/bin/zsh"))
    }
}
