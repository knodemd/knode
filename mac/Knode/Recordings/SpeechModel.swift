import CryptoKit
import Foundation
import Observation

/// A speech model file to download: pinned to one version, with its size and checksum.
struct SpeechModelFile: Hashable, Sendable {
    var name: String
    var file: String
    var url: URL
    var size: Int64
    var sha256: String

    /// OpenAI's Whisper large-v3-turbo (MIT), as whisper.cpp publishes it: about 100 languages.
    static let whisper = SpeechModelFile(
        name: "Whisper large v3 turbo",
        file: "ggml-large-v3-turbo-q5_0.bin",
        url: URL(string: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin")!,
        size: 574_041_195,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2"
    )

    /// Where it is kept: `$KNODE_HOME/models/whisper`.
    func location(in home: KnodeHome = .current) -> URL {
        home.url.appending(path: "models/whisper", directoryHint: .isDirectory).appending(path: file)
    }
}

enum SpeechModelError: Error, LocalizedError, Equatable {
    case badResponse(Int)
    case wrongFile

    var errorDescription: String? {
        switch self {
        case .badResponse(let status): String(localized: "The server answered with an error (\(String(status))). Try again later.")
        case .wrongFile: String(localized: "The file that came is not the expected one, so it was deleted. Try again.")
        }
    }
}

/// The optional speech model on this Mac: downloaded only when the person asks, checked against its
/// checksum before it is used, and removed when they ask.
@MainActor
@Observable
final class SpeechModelStore {
    enum State: Equatable, Sendable {
        case missing
        case downloading(Double)
        case checking
        case ready
        case failed(String)
    }

    private(set) var state: State
    let model: SpeechModelFile
    @ObservationIgnored let location: URL
    @ObservationIgnored private var task: Task<Void, Never>?

    init(model: SpeechModelFile = .whisper, home: KnodeHome = .current) {
        self.model = model
        location = model.location(in: home)
        state = Self.isInstalled(model, at: location) ? .ready : .missing
    }

    /// Only a file that passed the checksum is ever at the location, so its size is enough here.
    nonisolated static func isInstalled(_ model: SpeechModelFile, at location: URL) -> Bool {
        (try? location.resourceValues(forKeys: [.fileSizeKey]).fileSize).map(Int64.init) == model.size
    }

    var isBusy: Bool {
        switch state {
        case .downloading, .checking: true
        default: false
        }
    }

    func download() {
        guard task == nil, state != .ready else { return }
        state = .downloading(0)
        task = Task {
            defer { task = nil }
            do {
                try await fetch()
                state = .ready
            } catch {
                state = Task.isCancelled ? .missing : .failed(error.localizedDescription)
            }
        }
    }

    func cancel() { task?.cancel() }

    /// Waits for the download under way, if any.
    func wait() async { await task?.value }

    func remove() throws {
        guard !isBusy else { return }
        if FileManager.default.fileExists(atPath: location.path) { try FileManager.default.removeItem(at: location) }
        state = .missing
    }

    private func fetch() async throws {
        let folder = location.deletingLastPathComponent()
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let partial = folder.appending(path: model.file + ".download")
        try? FileManager.default.removeItem(at: partial)
        defer { try? FileManager.default.removeItem(at: partial) }

        let expected = Double(max(model.size, 1))
        let watcher = DownloadWatcher(destination: partial) { [weak self] bytes in
            Task { @MainActor in
                guard let self, case .downloading(let before) = self.state else { return }
                self.state = .downloading(min(max(Double(bytes) / expected, before), 1))
            }
        }
        let response = try await watcher.download(model.url)
        if let status = (response as? HTTPURLResponse)?.statusCode, status != 200 { throw SpeechModelError.badResponse(status) }
        state = .checking
        guard try await Self.sha256(of: partial) == model.sha256 else { throw SpeechModelError.wrongFile }
        try Task.checkCancellation()
        try? FileManager.default.removeItem(at: location)
        try FileManager.default.moveItem(at: partial, to: location)
    }

    @concurrent
    nonisolated static func sha256(of url: URL) async throws -> String {
        let file = try FileHandle(forReadingFrom: url)
        defer { try? file.close() }
        var hash = SHA256()
        while let data = try file.read(upToCount: 4 << 20), !data.isEmpty {
            try Task.checkCancellation()
            hash.update(data: data)
        }
        return hash.finalize().map { String(format: "%02x", $0) }.joined()
    }
}

/// One download to a file, with the bytes that came so far.
private final class DownloadWatcher: NSObject, URLSessionDownloadDelegate, @unchecked Sendable {
    private let destination: URL
    private let progress: @Sendable (Int64) -> Void
    private var continuation: CheckedContinuation<URLResponse?, any Error>?
    private var moveError: (any Error)?

    init(destination: URL, progress: @escaping @Sendable (Int64) -> Void) {
        self.destination = destination
        self.progress = progress
    }

    func download(_ url: URL) async throws -> URLResponse? {
        // An ephemeral session: no cookies and nothing kept of the request.
        let session = URLSession(configuration: .ephemeral, delegate: self, delegateQueue: nil)
        let task = session.downloadTask(with: url)
        defer { session.finishTasksAndInvalidate() }
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                self.continuation = continuation
                task.resume()
            }
        } onCancel: {
            task.cancel()
        }
    }

    func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask, didWriteData _: Int64, totalBytesWritten: Int64, totalBytesExpectedToWrite _: Int64) {
        progress(totalBytesWritten)
    }

    func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask, didFinishDownloadingTo location: URL) {
        do { try FileManager.default.moveItem(at: location, to: destination) } catch { moveError = error }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
        if let error = error ?? moveError {
            continuation?.resume(throwing: error)
        } else {
            continuation?.resume(returning: task.response)
        }
        continuation = nil
    }
}
