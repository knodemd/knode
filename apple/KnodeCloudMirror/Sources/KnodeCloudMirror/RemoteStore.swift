import Foundation

/// Somewhere that keeps the files of a folder for the devices of one person, such as iCloud. It
/// may take its time, deliver in any order and be out of reach. It never creates over a file that
/// is there, and it tells when it did not.
public protocol RemoteStore: Sendable {
    /// Starts telling `mirror` what happens. `fresh` forgets what was fetched and what waits to be
    /// sent, so everything arrives again.
    func start(_ mirror: any RemoteStoreDelegate, fresh: Bool) async throws
    /// Tells nothing more. What waits is kept for the next start.
    func stop() async
    /// Notes what to send. The store asks for the content when it is about to send it.
    func send(saves: [String], deletes: [String]) async
    /// Brings one file now, or nil when the store does not have it. Whoever asks owns the file it
    /// returns, and moves it or removes it.
    func fetch(_ path: String) async throws -> URL?
    /// Fetches and sends everything now. What goes wrong is told as an event.
    func syncNow() async
}

/// What a store asks and tells. Every call ends before the next begins.
public protocol RemoteStoreDelegate: Sendable {
    /// The content of a file to send, or nil when it is not to be sent any more. It does not
    /// change until the store says what became of it.
    func outgoing(_ path: String) async -> OutgoingFile?
    func handle(_ event: RemoteEvent) async
}

public struct OutgoingFile: Sendable {
    public let content: URL
    /// What the store said of the version this one replaces. Without it the file is a new one.
    public let tag: Data?

    public init(content: URL, tag: Data?) {
        self.content = content
        self.tag = tag
    }
}

public struct RemoteFile: Sendable {
    public let path: String
    /// Where its bytes are now. Nil for a big one, which only comes with `fetch`.
    public let content: URL?
    /// What the store needs to replace this version, kept as it is.
    public let tag: Data?

    public init(path: String, content: URL?, tag: Data?) {
        self.path = path
        self.content = content
        self.tag = tag
    }
}

public enum RemoteFailure: Error, Sendable, Equatable {
    /// The person has no room left.
    case quota
    /// Worth trying again, after these seconds if the store said so.
    case later(TimeInterval?)
    /// The version it replaces is gone.
    case gone
    /// It will not take it.
    case refused(String)
}

public enum RemoteCondition: Sendable, Equatable {
    case working
    case offline
    /// Nobody is signed in, or this device may not use the store.
    case noAccount
}

public enum RemoteEvent: Sendable {
    /// The account in use, by a name that says nothing. Always before anything of that account.
    case account(String)
    case condition(RemoteCondition)
    /// Files others sent, whose content the mirror takes before it returns.
    case arrived([RemoteFile])
    case removed([String])
    /// Everything there was has arrived.
    case caughtUp
    case saved([(path: String, tag: Data?)])
    case deleted([String])
    /// Not saved: this other one is there.
    case taken(RemoteFile)
    case failed(String, RemoteFailure)
    /// Someone removed everything from the store. It is not sent again unless the person says so.
    case erased
}
