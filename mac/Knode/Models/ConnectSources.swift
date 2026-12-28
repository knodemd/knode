import Foundation
import KnodeCore

/// How the Connect sheet notices that Full Disk Access was turned on, without the person clicking
/// anything: it asks Knode Service, which is what reads the source, and looks at whether this app
/// has access, which is what the person turns on in System Settings.
struct SourceAccessCheck: Sendable {
    /// What Knode Service says now about the source: its `readiness` in `sources.list`, or `nil`
    /// when it cannot tell (an older service, or a connector that cannot check cheaply).
    var service: @Sendable (_ source: String, _ space: URL) async -> SourceReadiness?
    /// Whether this app can read a place only Full Disk Access opens.
    var app: @Sendable () -> Bool
    /// Restarts Knode Service, so it starts with the access granted.
    var restartService: @MainActor () async -> Void
    var interval: Duration = .seconds(1)

    enum Decision: Equatable {
        /// Knode can read the source: go on.
        case granted
        /// This app has access but the service does not see it yet: restart it, once.
        case restartService
        /// Not yet.
        case wait
    }

    /// What to do after one check.
    static func decide(service: SourceReadiness?, appHasAccess: Bool, restarted: Bool) -> Decision {
        switch service {
        case .some(let readiness) where readiness.lacksFullDiskAccess:
            return appHasAccess && !restarted ? .restartService : .wait
        case .some:
            // Ready, or blocked by something access does not change (no Mail account yet): the
            // next steps say so.
            return .granted
        case nil:
            // The service cannot tell: trust what this app sees.
            return appHasAccess ? .granted : .wait
        }
    }

    /// The check of the app: Knode Service through `client`, this app with `probe`.
    static func live(client: any SourcesClient, probe: FullDiskAccessProbe = .live,
                     restartService: @escaping @MainActor () async -> Void) -> SourceAccessCheck {
        SourceAccessCheck(
            service: { source, space in
                guard let list = try? await client.list(in: space) else { return nil }
                return list.first { $0.id == source }?.readiness
            },
            app: { probe.hasAccess() },
            restartService: restartService
        )
    }
}

/// Whether this app has Full Disk Access: it tries to list folders of the home folder that macOS
/// opens only with it. Quiet: macOS shows no prompt for Full Disk Access.
struct FullDiskAccessProbe: Sendable {
    var home: URL
    var exists: @Sendable (URL) -> Bool
    var list: @Sendable (URL) throws -> [String]

    /// Folders only Full Disk Access opens, on every Mac or once the app is used.
    static let protectedFolders = ["Library/Safari", "Library/Mail", "Library/Messages", "Library/Containers/com.apple.stocks"]

    static let live = FullDiskAccessProbe(
        home: FileManager.default.homeDirectoryForCurrentUser,
        exists: { FileManager.default.fileExists(atPath: $0.path(percentEncoded: false)) },
        list: { try FileManager.default.contentsOfDirectory(atPath: $0.path(percentEncoded: false)) }
    )

    /// Whether one of the protected folders that exist can be listed.
    func hasAccess() -> Bool {
        Self.protectedFolders
            .map { home.appending(path: $0, directoryHint: .isDirectory) }
            .filter(exists)
            .contains { (try? list($0)) != nil }
    }
}

/// A guided way to connect a source: what its sign-in is filled in with, and a short guide shown
/// above it, such as Gmail through IMAP with an app password.
struct SourceConnectPreset: Equatable, Sendable {
    /// The sign-in step it fills in (`mail` for IMAP).
    var stepID: String
    var values: [String: String]
    var title: String
    var steps: [String]
    var linkTitle: String
    var link: URL

    /// Gmail over IMAP, signed in with an app password Google makes.
    static let gmailAppPassword = SourceConnectPreset(
        stepID: "mail",
        values: ["server": "imap.gmail.com"],
        title: String(localized: "Gmail with an app password"),
        steps: [
            String(localized: "Open App passwords in your Google account. It needs 2-Step Verification turned on."),
            String(localized: "Name it Knode and create it. Google shows a 16-letter password once."),
            String(localized: "Enter your Gmail address and paste that password here. Knode reads over TLS and changes nothing."),
        ],
        linkTitle: String(localized: "Open App passwords"),
        link: URL(string: "https://myaccount.google.com/apppasswords")!
    )

    /// Granola, signed in with an API key made in its app.
    static let granolaKey = SourceConnectPreset(
        stepID: "key",
        values: [:],
        title: String(localized: "An API key from Granola"),
        steps: [
            String(localized: "Open Personal API keys in Granola. It needs a Business or Enterprise plan."),
            String(localized: "Create a key with access to your personal notes and copy it. It does not need to delete anything."),
            String(localized: "Paste it here. A Granola folder named like one of your projects files its meetings there."),
        ],
        linkTitle: String(localized: "Open API keys"),
        link: URL(string: "https://grano.la/app?path=%2Fsettings%2Fintegrations%2Fapi-keys")!
    )

    /// The guide a source always shows when it signs in.
    static func standard(for source: String) -> SourceConnectPreset? {
        source == ConnectSources.granola ? .granolaKey : nil
    }
}

/// What a source's tile shows in Connect your things.
enum SourceTileState: Equatable {
    /// Not connected: one click connects it.
    case connect
    /// Connected and reading.
    case connected
    /// Connected or not, Knode cannot read it until access is given.
    case needsAccess
    /// Gmail in a build without Sign in with Google: other ways to read it.
    case otherWays
    /// This build cannot use it.
    case comingSoon(String)

    var label: String {
        switch self {
        case .connect, .otherWays: String(localized: "Connect")
        case .connected: String(localized: "Connected")
        case .needsAccess: String(localized: "Needs access")
        case .comingSoon: String(localized: "Coming soon")
        }
    }

    var isEnabled: Bool {
        if case .comingSoon = self { return false }
        return true
    }
}

/// The logic of Connect your things, apart from its views: which sources show, their state, and
/// how Gmail is connected.
enum ConnectSources {
    /// The connectors to show: every one `sources.list` gives that this Mac has, ready ones first
    /// and the ones this build cannot use last, keeping the service's order otherwise.
    static func tiles(_ sources: [SourceStatus]) -> [SourceStatus] {
        let shown = sources.filter { $0.isConnector && $0.state != .unavailable }
        let usable = shown.filter { $0.unsupportedReason == nil || $0.id == gmail }
        let soon = shown.filter { $0.unsupportedReason != nil && $0.id != gmail }
        return usable + soon
    }

    static func state(of source: SourceStatus) -> SourceTileState {
        if source.isConnected {
            switch source.state {
            case .needsAttention: return .needsAccess
            default: return .connected
            }
        }
        if let reason = source.unsupportedReason {
            return source.id == gmail ? .otherWays : .comingSoon(reason)
        }
        if source.readiness?.lacksFullDiskAccess == true { return .needsAccess }
        return .connect
    }

    static let gmail = "gmail"
    static let appleMail = "apple-mail"
    static let imap = "imap"
    static let granola = "granola"

    /// How Apple Mail can stand in for Gmail.
    enum AppleMailOption: Equatable {
        /// Connect Apple Mail: it has an account, or Knode cannot tell until it has access.
        case connect
        /// Mail has no account yet: open it and add the Gmail account first.
        case addAccount
    }

    /// The ways to read Gmail when this build has no Sign in with Google, in the order to offer
    /// them: Apple Mail, then IMAP with an app password.
    struct GmailWays: Equatable {
        var appleMail: AppleMailOption?
        var appPassword: Bool
    }

    /// `nil` when Gmail signs in with Google in this build; the other ways otherwise.
    static func gmailWays(in sources: [SourceStatus]) -> GmailWays? {
        guard let gmail = sources.first(where: { $0.id == gmail }), gmail.unsupportedReason != nil else { return nil }
        let mail = sources.first { $0.id == appleMail && $0.state != .unavailable }
        let appleMail: AppleMailOption? = mail.map { mail in
            if case .blocked(kind: "unavailable", _) = mail.readiness { return .addAccount }
            return .connect
        }
        let imap = sources.contains { $0.id == imap && $0.unsupportedReason == nil && $0.state != .unavailable }
        return GmailWays(appleMail: appleMail, appPassword: imap)
    }

    /// Who reads what comes into a space. Access is given per space, so whoever reads it reads the
    /// mail and the chats a source brings in too.
    static func readers(of space: URL, among agents: [AgentInfo]) -> [String] {
        // A grant whose level cannot be read now counts: never say nobody reads it without knowing.
        agents.filter { agent in agent.validKey != nil && agent.grant(for: space).map { $0.level != GrantLevel.none } == true }
            .map { ConnectableAgent(agent: $0.name)?.title ?? $0.name }
    }

    /// A space no agent reads, to bring private things into: the first of the person's own that is
    /// not their default one, which agents connected later get.
    static func privateSpace(_ spaces: [SpaceItem], agents: [AgentInfo]) -> SpaceItem? {
        spaces.first { !$0.isDefault && readers(of: $0.url, among: agents).isEmpty }
    }

    /// The spaces kept from agents, which take a word of the person to leave this Mac. While no agent
    /// reads any space nobody was kept out of one.
    static func privateSpaces(_ spaces: [SpaceItem], agents: [AgentInfo]) -> Set<URL> {
        guard spaces.contains(where: { !readers(of: $0.url, among: agents).isEmpty }) else { return [] }
        return Set(spaces.filter { !$0.isDefault && readers(of: $0.url, among: agents).isEmpty }.map(\.url))
    }

    /// `privateSpaces` with the agents there are now, or nil when they could not be read.
    @MainActor
    static func keptFromAgents(_ spaces: [SpaceItem], agents: AgentsModel) async -> Set<URL>? {
        await agents.load()
        guard agents.state == .loaded, agents.errorMessage == nil else { return nil }
        return privateSpaces(spaces, agents: agents.agents)
    }

    /// `name`, or `name 2` and so on when `folder` has a space of that name.
    static func freeName(_ name: String, in folder: URL) -> String {
        let names = [name] + (2 ... 99).map { "\(name) \($0)" }
        return names.first { !FileManager.default.fileExists(atPath: folder.appending(path: KnodeCore.packageName(name: $0)).path(percentEncoded: false)) } ?? name
    }

    /// The space Connect your things starts on: the default space, else the open one, else the
    /// first.
    static func initialSpace(_ spaces: [SpaceItem], selected: URL?) -> URL? {
        spaces.first(where: \.isDefault)?.url ?? selected.flatMap { url in spaces.first { $0.url == url }?.url } ?? spaces.first?.url
    }
}
