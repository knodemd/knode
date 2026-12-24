import Foundation
import KnodeCore
import Network
import Synchronization

/// Brings the pieces of the search model to this device.
@MainActor
protocol ModelFetching: AnyObject {
    /// Told what happens, on the main actor.
    var tell: (@MainActor (ModelFetchEvent) -> Void)? { get set }
    /// Brings these pieces, and no others: only over Wi-Fi unless `mobileData` is on.
    func fetch(_ pieces: [MeaningPiece], mobileData: Bool)
    func stop()
    /// Returns once what the system had to tell after waking the app is told.
    func finishEvents() async
}

enum ModelFetchEvent: Equatable {
    /// How much of a piece is here, by the name of its file.
    case progress(piece: String, bytes: Int64)
    case arrived(piece: String)
    /// The network at hand is not one the person agreed to, or there is none.
    case waiting(Bool)
    case failed(String)
}

/// The system downloads the pieces, also while the app is suspended or closed.
@MainActor
final class ModelFetcher: ModelFetching {
    nonisolated static let id = "md.knode.model"

    var tell: (@MainActor (ModelFetchEvent) -> Void)?
    /// A server to ask instead of the one the core names, with the same paths. For tests.
    private let server: String?
    private let events = Events()
    private lazy var session: URLSession = {
        let settings = URLSessionConfiguration.background(withIdentifier: Self.id)
        settings.isDiscretionary = false
        settings.sessionSendsLaunchEvents = true
        settings.httpMaximumConnectionsPerHost = 2
        settings.urlCache = nil
        events.tell = { [weak self] event in Task { @MainActor in self?.tell?(event) } }
        return URLSession(configuration: settings, delegate: events, delegateQueue: nil)
    }()
    private var monitor: NWPathMonitor?
    /// Moves on every call, so a slow answer of the system to an older one changes nothing.
    private var turn = 0

    init(server: String? = nil) { self.server = server }

    func fetch(_ pieces: [MeaningPiece], mobileData: Bool) {
        turn += 1
        let now = turn
        events.places.withLock { $0 = Dictionary(uniqueKeysWithValues: pieces.map { ($0.name, URL(filePath: $0.path)) }) }
        watchNetwork(mobileData: mobileData)
        Task {
            let running = await session.allTasks
            guard now == turn else { return }
            var left = Dictionary(uniqueKeysWithValues: pieces.map { ($0.name, $0) })
            for task in running {
                // The system still has it from before, maybe since the app was closed, or is about to
                // hand it over.
                if let name = task.taskDescription, left[name] != nil, task.originalRequest?.allowsCellularAccess == mobileData, task.state != .canceling {
                    left[name] = nil
                } else { task.cancel() }
            }
            // One that ended with the app closed was handed over while the system answered.
            for piece in pieces where FileManager.default.fileExists(atPath: piece.path) { left[piece.name] = nil }
            for piece in pieces where left[piece.name] != nil {
                guard let url = URL(string: server.map { piece.url.replacing(#/^https://[^/]+/#, with: $0) } ?? piece.url) else { continue }
                var request = URLRequest(url: url)
                request.setValue(piece.range, forHTTPHeaderField: "Range")
                request.allowsCellularAccess = mobileData
                request.allowsExpensiveNetworkAccess = mobileData
                request.allowsConstrainedNetworkAccess = mobileData
                let task = session.downloadTask(with: request)
                task.taskDescription = piece.name
                task.countOfBytesClientExpectsToReceive = Int64(piece.length)
                task.resume()
            }
        }
    }

    func stop() {
        turn += 1
        monitor?.cancel()
        monitor = nil
        events.places.withLock { $0 = [:] }
        session.getAllTasks { $0.forEach { $0.cancel() } }
    }

    func finishEvents() async {
        _ = session
        await withCheckedContinuation { continuation in events.whenDone(continuation) }
    }

    private func watchNetwork(mobileData: Bool) {
        monitor?.cancel()
        let monitor = NWPathMonitor()
        monitor.pathUpdateHandler = { [weak self] path in
            let waits = path.status != .satisfied || (!mobileData && (path.isExpensive || path.isConstrained))
            Task { @MainActor in self?.tell?(.waiting(waits)) }
        }
        monitor.start(queue: .global(qos: .utility))
        self.monitor = monitor
    }

    /// What the system tells, on a queue of its own.
    private final class Events: NSObject, URLSessionDownloadDelegate, @unchecked Sendable {
        /// Set once, before the session exists.
        var tell: (@Sendable (ModelFetchEvent) -> Void)?
        /// Where each piece goes. One that is not here was given up.
        let places = Mutex<[String: URL]>([:])
        private let done = Mutex<(told: Bool, waiting: [CheckedContinuation<Void, Never>])>((false, []))

        func whenDone(_ continuation: CheckedContinuation<Void, Never>) {
            let isDone = done.withLock { done in
                defer { done.told = false }
                if !done.told { done.waiting.append(continuation) }
                return done.told
            }
            if isDone { continuation.resume() }
        }

        func urlSessionDidFinishEvents(forBackgroundURLSession session: URLSession) {
            let waiting = done.withLock { done in
                defer { done.waiting = [] }
                done.told = done.waiting.isEmpty
                return done.waiting
            }
            waiting.forEach { $0.resume() }
        }

        func urlSession(_ session: URLSession, downloadTask task: URLSessionDownloadTask, didWriteData _: Int64, totalBytesWritten: Int64, totalBytesExpectedToWrite _: Int64) {
            guard let name = task.taskDescription, places.withLock({ $0[name] != nil }) else { return }
            tell?(.progress(piece: name, bytes: totalBytesWritten))
        }

        func urlSession(_ session: URLSession, downloadTask task: URLSessionDownloadTask, didFinishDownloadingTo location: URL) {
            guard let name = task.taskDescription, let place = places.withLock({ $0[name] }) else { return }
            let status = (task.response as? HTTPURLResponse)?.statusCode ?? 0
            let size = (try? location.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0
            guard status == 200 || status == 206, Int64(size) == task.countOfBytesClientExpectsToReceive else {
                tell?(.failed(String(localized: "The server that keeps the search model answered with something else (\(status)). Try again later.")))
                return
            }
            do {
                // The system deletes its file when this returns.
                try FileManager.default.createDirectory(at: place.deletingLastPathComponent(), withIntermediateDirectories: true)
                try? FileManager.default.removeItem(at: place)
                try FileManager.default.moveItem(at: location, to: place)
                tell?(.arrived(piece: name))
            } catch { tell?(.failed(error.localizedDescription)) }
        }

        func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
            guard let error, (error as? URLError)?.code != .cancelled,
                  let name = task.taskDescription, places.withLock({ $0[name] != nil }) else { return }
            tell?(.failed(error.localizedDescription))
        }
    }
}

extension MeaningPiece {
    /// The name of its file, which is its own among the pieces. The folder may move between launches.
    var name: String { URL(filePath: path).lastPathComponent }
}
