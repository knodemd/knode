import Foundation

/// A way out of this device for some spaces: the person's iCloud, or a Knode server.
struct SyncCarrierInfo: Codable, Hashable, Identifiable, Sendable {
    enum Kind: Codable, Hashable, Sendable {
        case iCloud
        case server(String)
    }

    var id: String
    var kind: Kind

    var address: String? { if case .server(let url) = kind { url } else { nil } }
    var isServer: Bool { address != nil }
    /// How people call it: iCloud, or the server by its name.
    var name: String {
        guard let address else { return String(localized: "iCloud") }
        return URL(string: address).flatMap { url in url.host().map { host in url.port.map { "\(host):\($0)" } ?? host } } ?? address
    }
}

/// A link anyone can open, as its screen shows it.
struct OpenLink: Identifiable, Equatable {
    var id: String
    /// Only the device that made it knows.
    var title: String?
    var expiresAt: Int64?
    /// Something it shows is not on this device any more, and it still does.
    var isGone = false
    var over: SyncBook.Linked.Over?

    var hasEnded: Bool { if case .ended = over { true } else { false } }
}

/// What this device remembers about sync between launches. It holds no secret: those are in the
/// Keychain.
struct SyncBook: Codable, Equatable {
    struct Space: Codable, Equatable {
        var carrier: String
        var role: Role?
        /// Whether the person knows already that they may only read it.
        var toldReadOnly = false
        var syncedAt: Date?
        var over: String?
    }

    var carriers: [SyncCarrierInfo] = []
    var spaces: [String: Space] = [:]
    /// A recovery phrase was made for a server and the person has not said that they kept it.
    var phraseUnseen = false
    /// The titles of the notes with a link, which the server does not know.
    var links: [String: String] = [:]
    /// What each of those links shows. Optional: a book of before has none.
    var linked: [String: Linked]?

    struct Linked: Codable, Equatable {
        enum Over: Codable, Equatable {
            /// Its server has not answered yet, and the link still works.
            case ending
            case ended(Date)
        }

        var space: String
        var carrier: String
        var notes: [String]
        /// When it ends by itself.
        var ends: Date?
        /// A note it shows was erased for good.
        var over: Over?

        /// Whether it has not ended by itself.
        var works: Bool { (ends ?? .distantFuture) > .now }
    }

    static func read(_ file: URL) -> SyncBook {
        (try? Data(contentsOf: file)).flatMap { try? JSONDecoder().decode(SyncBook.self, from: $0) } ?? SyncBook()
    }

    func write(_ file: URL) throws {
        try JSONEncoder().encode(self).write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
    }
}
