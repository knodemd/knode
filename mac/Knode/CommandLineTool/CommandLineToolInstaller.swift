import AppKit
import Foundation

/// Installs and uninstalls the `knode` command as `CommandLineTool` decides, asking for an
/// administrator's password when the folder needs one, and tells the person what happened.
@MainActor
final class CommandLineToolInstaller {
    /// Where the app made its link, so uninstalling removes only that one.
    static let installedLinkKey = "KnodeCommandLineToolLink"
    /// Set once the app has offered to install the command.
    static let offeredKey = "KnodeCommandLineToolOffered"
    /// The other copy of Knode the person chose to keep the command pointing at, so the app asks
    /// again only when the link points at a different one.
    static let keptStaleLinkKey = "KnodeCommandLineToolKeptStaleLink"

    let tool: CommandLineTool
    private let defaults: UserDefaults
    private let prompts: KPrompts
    /// An offer waits for its answer.
    private var isOffering = false

    init(tool: CommandLineTool = .forThisApp, defaults: UserDefaults = .standard, prompts: KPrompts = .shared) {
        self.tool = tool
        self.defaults = defaults
        self.prompts = prompts
    }

    var installedLink: URL? {
        defaults.string(forKey: Self.installedLinkKey).map { URL(filePath: $0) }
    }

    /// Whether the app made a link that is still there.
    var canUninstall: Bool {
        tool.uninstallPlan(installedLink: installedLink) != .nothing
    }

    // MARK: First run

    /// On every launch: when `knode` runs another copy of Knode, offers to point it at this one;
    /// otherwise, on the first run, offers to install it.
    func offerOnLaunch() async {
        if case .staleLink(let link) = tool.status() {
            await offerToRelink(link)
        } else {
            await offerOnFirstRun()
        }
    }

    /// The command is a link into another copy of Knode, gone or elsewhere: agents and the
    /// terminal would keep running that copy's version. Asked once per other copy. On the first
    /// run, pointing it at this copy also goes on to Connect your agents.
    private func offerToRelink(_ link: URL) async {
        guard !isOffering else { return }
        isOffering = true
        let firstRun = !defaults.bool(forKey: Self.offeredKey)
        // Only once answered: the app may quit before.
        defer { isOffering = false; defaults.set(true, forKey: Self.offeredKey) }
        let destination = tool.staleLinkDestination(link)
        let other = destination.flatMap(CommandLineTool.app(containing:))?.path(percentEncoded: false)
        let key = other ?? destination?.path(percentEncoded: false) ?? link.path(percentEncoded: false)
        guard defaults.string(forKey: Self.keptStaleLinkKey) != key else { return }
        let file = link.path(percentEncoded: false)
        let elsewhere = other.map { String(localized: "\(file) runs the knode command inside another copy of Knode, at \($0).") }
            ?? String(localized: "\(file) runs the knode command inside a copy of Knode that is no longer there.")
        let message = elsewhere + " " + String(localized: "Claude Code, Codex and your terminal use that one until it points to this copy.")
        if await prompts.ask(String(localized: "Use this copy of Knode for the knode command?"), message, confirm: String(localized: "Use This Copy"), cancel: String(localized: "Keep It")) {
            if await install(), firstRun { readyOnThisFirstRun() }
        } else {
            defaults.set(key, forKey: Self.keptStaleLinkKey)
        }
    }

    /// What to do once the command is installed on the first run: Connect your agents.
    private var onReadyOnFirstRun: (@MainActor () -> Void)?
    /// The command became ready on the first run before anyone asked to be told.
    private var readyOnFirstRun = false

    /// Runs `action` once the `knode` command is installed on the first run, or now if it already
    /// was. Never on a later run.
    func whenReadyOnFirstRun(_ action: @escaping @MainActor () -> Void) {
        if readyOnFirstRun {
            readyOnFirstRun = false
            action()
        } else {
            onReadyOnFirstRun = action
        }
    }

    private func readyOnThisFirstRun() {
        if let action = onReadyOnFirstRun {
            onReadyOnFirstRun = nil
            action()
        } else {
            readyOnFirstRun = true
        }
    }

    /// On the first run, offers to install the command, unless one is installed already. Once it
    /// is installed, or when it already was, the app goes on to Connect your agents.
    func offerOnFirstRun() async {
        guard !defaults.bool(forKey: Self.offeredKey), !isOffering else { return }
        isOffering = true
        defer { isOffering = false; defaults.set(true, forKey: Self.offeredKey) }
        guard case .link = tool.installPlan() else { readyOnThisFirstRun(); return }
        let message = String(localized: "With the knode command, Claude Code, Codex and your terminal can use Knode.")
            + " " + String(localized: "You can also install it later from the Knode menu.")
        if await prompts.ask(String(localized: "Install the knode command?"), message, confirm: String(localized: "Install"), cancel: String(localized: "Not Now")), await install() { readyOnThisFirstRun() }
    }

    // MARK: Install and uninstall

    /// Installs the command, or says why there is nothing to do. Returns whether the command is
    /// installed afterwards.
    @discardableResult
    func install() async -> Bool {
        switch tool.installPlan() {
        case .alreadyInstalled(let link):
            await inform(String(localized: "The knode command is installed"), String(localized: "\(link.path(percentEncoded: false)) runs the knode command inside Knode."))
            return true
        case .useExisting(let url, let homebrew):
            await inform(homebrew ? String(localized: "The knode command is installed with Homebrew") : String(localized: "The knode command is installed already"), String(localized: "Knode uses \(url.path(percentEncoded: false)) and installs nothing."))
            return true
        case .link(let link, let needsAdministrator):
            do {
                try makeLink(at: link, needsAdministrator: needsAdministrator)
                defaults.set(link.path(percentEncoded: false), forKey: Self.installedLinkKey)
                await inform(String(localized: "The knode command is installed"), String(localized: "Open a new terminal window and run knode --help."))
                return true
            } catch CommandLineToolError.cancelled {
                return false
            } catch {
                await fail(String(localized: "The knode command could not be installed"), error, link: link)
                return false
            }
        }
    }

    /// Removes the link the app made, and nothing else.
    func uninstall() async {
        switch tool.uninstallPlan(installedLink: installedLink) {
        case .nothing:
            defaults.removeObject(forKey: Self.installedLinkKey)
            await inform(String(localized: "Nothing to uninstall"), String(localized: "Knode did not install the knode command, so it leaves it as it is."))
        case .remove(let link, let needsAdministrator):
            do {
                if needsAdministrator {
                    try runAsAdministrator("/bin/rm -f \(Self.quoted(link))")
                } else {
                    try tool.fileSystem.removeItem(at: link)
                }
                defaults.removeObject(forKey: Self.installedLinkKey)
                await inform(String(localized: "The knode command is uninstalled"), String(localized: "\(link.path(percentEncoded: false)) was removed."))
            } catch CommandLineToolError.cancelled {
                return
            } catch {
                await fail(String(localized: "The knode command could not be uninstalled"), error, link: nil)
            }
        }
    }

    private func makeLink(at link: URL, needsAdministrator: Bool) throws {
        let binary = tool.bundledBinary
        if needsAdministrator {
            let folder = link.deletingLastPathComponent()
            try runAsAdministrator("/bin/mkdir -p \(Self.quoted(folder)) && /bin/ln -sfh \(Self.quoted(binary)) \(Self.quoted(link))")
        } else {
            // Only a stale link to Knode is ever replaced: the plan never points at anything else.
            if tool.fileSystem.destinationOfSymbolicLink(at: link) != nil { try tool.fileSystem.removeItem(at: link) }
            try tool.fileSystem.createSymbolicLink(at: link, pointingTo: binary)
        }
    }

    /// Runs a shell command as an administrator, after macOS asks for the password.
    private func runAsAdministrator(_ command: String) throws {
        let script = "do shell script \"\(Self.appleScriptEscaped(command))\" with administrator privileges"
        var error: NSDictionary?
        NSAppleScript(source: script)?.executeAndReturnError(&error)
        guard let error else { return }
        // -128: the person cancelled the password dialog.
        if (error[NSAppleScript.errorNumber] as? Int) == -128 { throw CommandLineToolError.cancelled }
        throw CommandLineToolError.failed(error[NSAppleScript.errorMessage] as? String ?? String(localized: "unknown error"))
    }

    // MARK: Messages

    private func inform(_ title: String, _ message: String) async {
        await prompts.tell(title, message)
    }

    private func fail(_ title: String, _ error: any Error, link: URL?) async {
        var message = error.localizedDescription
        if let link {
            message += "\n\n" + String(localized: "To install it yourself, run in Terminal:") + "\nsudo ln -sf \(Self.quoted(tool.bundledBinary)) \(Self.quoted(link))"
        }
        await prompts.tell(title, message)
    }

    // MARK: Quoting

    /// A path quoted for the shell.
    nonisolated static func quoted(_ url: URL) -> String {
        "'" + url.path(percentEncoded: false).replacing("'", with: "'\\''") + "'"
    }

    /// Text made safe inside an AppleScript string literal.
    nonisolated static func appleScriptEscaped(_ text: String) -> String {
        text.replacing("\\", with: "\\\\").replacing("\"", with: "\\\"")
    }
}

enum CommandLineToolError: Error, LocalizedError {
    case cancelled
    case failed(String)

    var errorDescription: String? {
        switch self {
        case .cancelled: String(localized: "Cancelled.")
        case .failed(let message): message
        }
    }
}

extension CommandLineTool {
    /// The command inside this app, searched for where a shell would find it.
    static var forThisApp: CommandLineTool {
        CommandLineTool(
            bundledBinary: Bundle.main.bundleURL.appending(path: "Contents/Helpers/knode"),
            searchDirectories: searchDirectories(
                path: ProcessInfo.processInfo.environment["PATH"],
                userHome: FileManager.default.homeDirectoryForCurrentUser
            )
        )
    }
}

/// Offers to move Knode to the Applications folder when it runs from its disk image, Downloads or
/// any other folder, as `ApplicationLocation` decides, and opens the moved copy.
@MainActor
final class ApplicationMover {
    /// The folder the person chose to keep Knode in, so the app does not ask again for it.
    static let keptLocationKey = "KnodeKeptApplicationLocation"

    private let defaults: UserDefaults
    private let manager = FileManager.default
    private let prompts: KPrompts

    init(defaults: UserDefaults = .standard, prompts: KPrompts = .shared) {
        self.defaults = defaults
        self.prompts = prompts
    }

    /// Asks, and moves the app if the person agrees. Returns true when the moved copy is opening
    /// and this one is about to quit. With `evenIfDeclined`, because the person asked, it asks
    /// even when they chose to keep Knode where it is before.
    func offerToMove(bundle: URL = Bundle.main.bundleURL, evenIfDeclined: Bool = false) async -> Bool {
        let location = ApplicationLocation(bundle: bundle, home: manager.homeDirectoryForCurrentUser)
        let path = bundle.path(percentEncoded: false)
        guard location.shouldOfferMove, evenIfDeclined || defaults.string(forKey: Self.keptLocationKey) != path else { return false }
        let destination = URL(filePath: "/Applications").appending(path: bundle.lastPathComponent)
        let replaces = manager.fileExists(atPath: destination.path(percentEncoded: false))
        var message = location == .diskImage || location == .translocated
            ? String(localized: "Knode is running from its disk image. In Applications it stays when the image is ejected, and the knode command your agents use keeps working.")
            : String(localized: "Knode is running from \(bundle.deletingLastPathComponent().path(percentEncoded: false)). In Applications it stays put, and the knode command your agents use keeps working.")
        if replaces {
            message += "\n\n" + Self.replacementNote(existing: Self.version(of: destination), this: Self.version(of: bundle))
        }
        guard await prompts.ask(String(localized: "Move Knode to the Applications folder?"), message, confirm: String(localized: "Move to Applications"), cancel: String(localized: "Do Not Move")) else {
            defaults.set(path, forKey: Self.keptLocationKey)
            return false
        }
        do {
            if manager.fileExists(atPath: destination.path(percentEncoded: false)) {
                try manager.trashItem(at: destination, resultingItemURL: nil)
            }
            if location.removesOriginal {
                try manager.moveItem(at: bundle, to: destination)
            } else {
                try manager.copyItem(at: bundle, to: destination)
            }
        } catch {
            await prompts.tell(String(localized: "Knode could not be moved"), error.localizedDescription + "\n\n" + String(localized: "Drag Knode to the Applications folder in Finder, then open it from there."))
            return false
        }
        NSWorkspace.shared.openApplication(at: destination, configuration: NSWorkspace.OpenConfiguration()) { _, _ in
            Task { @MainActor in NSApp.terminate(nil) }
        }
        return true
    }

    /// The version an app bundle declares, if it can be read.
    private static func version(of app: URL) -> String? {
        Bundle(url: app)?.infoDictionary?["CFBundleShortVersionString"] as? String
    }

    /// What the alert says when a copy of Knode in Applications is about to go to the Trash.
    nonisolated static func replacementNote(existing: String?, this: String?) -> String {
        let copy = existing.map { String(localized: "The copy of Knode already in Applications (version \($0)) will be moved to the Trash") }
            ?? String(localized: "The copy of Knode already in Applications will be moved to the Trash")
        return this.map { String(localized: "\(copy) and replaced by this one (version \($0)).") } ?? String(localized: "\(copy) and replaced by this one.")
    }
}
