import Foundation

/// Where Knode keeps its own files, and where Knode Service listens.
///
/// The Knode home is `$KNODE_HOME` when it is set, else `~/Library/Application Support/Knode`.
public struct KnodeHome: Sendable, Equatable {
    public var url: URL

    public init(url: URL) {
        self.url = url
    }

    /// The Knode home of this process.
    public static var current: KnodeHome {
        resolve(environment: ProcessInfo.processInfo.environment, userHome: FileManager.default.homeDirectoryForCurrentUser)
    }

    static func resolve(environment: [String: String], userHome: URL) -> KnodeHome {
        if let home = environment["KNODE_HOME"], !home.isEmpty {
            return KnodeHome(url: URL(filePath: home, directoryHint: .isDirectory))
        }
        return KnodeHome(url: userHome.appending(path: "Library/Application Support/Knode", directoryHint: .isDirectory))
    }

    /// Gives this process an empty home and an empty folder of spaces, unless it was started with its own.
    /// Tests run inside the app, and without this it opened the spaces of whoever ran them, and brought
    /// them to the version of the format it was built with.
    static func leaveThePersonsOwn() {
        let environment = ProcessInfo.processInfo.environment
        // Short: the path of a socket has little room.
        let folder = URL(filePath: "/tmp/knode-tests-\(getpid())", directoryHint: .isDirectory)
        for (name, place) in [("KNODE_HOME", "home"), ("KNODE_SPACES_DIR", "spaces")] where environment[name] == nil {
            let place = folder.appending(path: place, directoryHint: .isDirectory)
            try? FileManager.default.createDirectory(at: place, withIntermediateDirectories: true)
            setenv(name, place.path(percentEncoded: false), 1)
        }
        atexit { try? FileManager.default.removeItem(at: URL(filePath: "/tmp/knode-tests-\(getpid())")) }
    }

    /// The Unix socket of Knode Service: `$KNODE_HOME/service.sock`.
    public var socketURL: URL { url.appending(path: "service.sock", directoryHint: .notDirectory) }
}

extension KnodeHome {
    /// Where the speech models are kept: `$KNODE_HOME/models`.
    var speechModels: URL { url.appending(path: "models", directoryHint: .isDirectory) }
}
