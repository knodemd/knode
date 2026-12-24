import Foundation

/// What the mirror knows to be in the store. It lives outside the folder, and a mark in the folder
/// says that both are about each other: a folder that was emptied, replaced or put back from a copy
/// does not have it, and then nothing that is missing in it was deleted.
struct Journal: Codable, Sendable {
    struct Entry: Codable, Sendable {
        /// The hash of what the store has. Nil for a big file that was never here.
        var hash: Data?
        /// The size and the time of the file here when it was the same.
        var size: Int?
        var modified: Double?
        /// Whether it is, or was, in the folder. One that is not was never deleted.
        var here: Bool
        /// Only of a file that is written again.
        var tag: Data?
        /// Of a snapshot, what it covers.
        var cursor: String?
    }

    var id = UUID().uuidString
    var account: String?
    var files: [String: Entry] = [:]
    /// Files the store no longer has, until it is clear whether a snapshot covers them.
    var removed: Set<String> = []
    var attention: Paused?
    /// Everything was erased in the store, and the person has not said to go on. It is still to be
    /// answered when another question, such as `otherAccount`, is asked first.
    var erased: Bool?
    /// The person said to start again after everything was erased, and no account was there yet.
    var accepted: Bool?

    enum Paused: String, Codable, Sendable { case otherAccount, erased }

    static func read(_ file: URL) -> Journal? {
        (try? Data(contentsOf: file)).flatMap { try? JSONDecoder().decode(Journal.self, from: $0) }
    }

    func write(_ file: URL) throws {
        try JSONEncoder().encode(self).write(to: file, options: .atomic)
    }
}
