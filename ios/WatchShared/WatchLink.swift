import Foundation

/// What the iPhone and the Apple Watch say to each other.
///
/// The watch only records: it sends each recording as a file, and keeps it until the iPhone answers
/// that it has it. The iPhone tells the watch where recordings go, so a project can be chosen there.
enum WatchLink {
    /// A project recordings can go to.
    struct Project: Codable, Hashable, Identifiable, Sendable {
        var id: String
        var title: String
    }

    /// Where the recordings of the watch go: a space of the iPhone and its projects.
    struct Destination: Codable, Equatable, Sendable {
        var space: String
        var spaceName: String
        var projects: [Project]
        /// The most projects sent: the system limits the size of the message.
        static let maxProjects = 50
    }

    enum Kind: String, Codable, Sendable { case voiceNote, meeting }

    /// What goes beside the sound.
    struct Recording: Codable, Equatable, Identifiable, Sendable {
        /// Made by the watch. A recording sent twice is one because of it.
        var id: UUID
        var kind: Kind
        var title: String
        var startedAt: Date
        /// The space of the project, or the one recordings went to. The iPhone chooses without it.
        var space: String?
        var project: String?
    }

    private static let key = "knode"
    private static let receivedKey = "received"

    static func message(_ value: some Encodable) -> [String: Any] {
        guard let data = try? JSONEncoder().encode(value) else { return [:] }
        return [key: data]
    }

    static func read<T: Decodable>(_ type: T.Type, from message: [String: Any]?) -> T? {
        (message?[key] as? Data).flatMap { try? JSONDecoder().decode(type, from: $0) }
    }

    /// The answer of the iPhone: it has the recording, and the watch can let it go.
    static func received(_ id: UUID) -> [String: Any] { [receivedKey: id.uuidString] }

    static func receivedID(in message: [String: Any]) -> UUID? {
        (message[receivedKey] as? String).flatMap(UUID.init(uuidString:))
    }
}
