import CryptoKit
import Foundation
import Observation
import Synchronization

/// One file of the speech models: pinned to one version, with its size and checksum.
struct SpeechModelFile: Hashable, Sendable {
    /// Where it goes in the folder of the models.
    var path: String
    var url: URL
    var size: Int64
    var sha256: String
}

/// Models that work on recordings on this device. Apple's recognition writes them without any; `voices`
/// is small and tells who talks, and `transcription` is large and makes fewer mistakes.
struct SpeechModel: Hashable, Sendable {
    var files: [SpeechModelFile]
    var size: Int64 { files.reduce(0) { $0 + $1.size } }

    private static let writer = SpeechModelFile(
        path: "whisper/ggml-large-v3-turbo-q5_0.bin",
        url: URL(string: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin")!,
        size: 574_041_195,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2"
    )
    private static let detector = SpeechModelFile(
        path: "whisper/ggml-silero-v5.1.2.bin",
        url: URL(string: "https://huggingface.co/ggml-org/whisper-vad/resolve/9ffd54a1e1ee413ddf265af9913beaf518d1639b/ggml-silero-v5.1.2.bin")!,
        size: 885_098,
        sha256: "29940d98d42b91fbd05ce489f3ecf7c72f0a42f027e4875919a28fb4c04ea2cf"
    )

    /// OpenAI's Whisper large-v3-turbo (MIT) and Silero VAD (MIT), as whisper.cpp publishes them, and
    /// the speaker models of pyannote and WeSpeaker, as FluidAudio converts them (CC BY 4.0).
    static let voicesRevision = "df2625ac79a7ac6b65ad868fee6d80f320da4232"
    static let voices = SpeechModel(files: [
        ("Segmentation.mlmodelc/coremldata.bin", 812 as Int64, "ea51481b8bd3e496ad3cf16f066ddaa37f20e8772eaac76b3393c28de20e06bc"),
        ("Segmentation.mlmodelc/metadata.json", 3410, "88dbf0b07208fe142e1729c2b4c974ad3599fcb2ae5d5f18fce782b225384124"),
        ("Segmentation.mlmodelc/model.mil", 43_063, "d37e4ce30b406a6b34f765f769b9baed3178cc0c2b2e299c641daa43a052dd3f"),
        ("Segmentation.mlmodelc/analytics/coremldata.bin", 243, "64265f8e7ad41a5f68d630c15288c2499cca5892ad49e20096819cdeac004cdb"),
        ("Segmentation.mlmodelc/weights/weight.bin", 5_959_360, "c3189a64946c75bc24fcb98afe89ad78c52bdbadfdf65e857fb1b81e2cc9fbb2"),
        ("Embedding.mlmodelc/coremldata.bin", 704, "4a705bac27d151d9642f37609296042a15602a42253039e0921dc9e75da7e004"),
        ("Embedding.mlmodelc/metadata.json", 2818, "1854371eb6b438fb8aeac96afb45c999af7902581c06afdfcd7ff3cb1ce66be5"),
        ("Embedding.mlmodelc/model.mil", 78_432, "22fa958aef72a561c21f874a07cbdcd30fdf40ee961c0bc2fb67c119273b46d3"),
        ("Embedding.mlmodelc/analytics/coremldata.bin", 243, "8d6706436639b53830b4dbe8aaf9c9a843f7f582d63e16f3cb8bb7c6ccd58682"),
        ("Embedding.mlmodelc/weights/weight.bin", 13_412_288, "99356b2985b8d43880a657024d941d450b38820451ccff903f76ed4e52d1868b"),
        ("PldaRho.mlmodelc/coremldata.bin", 763, "4d9741477f721c79b09fcdfe455110c4b7d4272e2de3496bf1729d966d3ee418"),
        ("PldaRho.mlmodelc/metadata.json", 2749, "b314cf25a93e46b4076883a6f5a2f8848b73c3851bd9d36074d067f35a1c7945"),
        ("PldaRho.mlmodelc/model.mil", 7613, "83aee2e5310d19b5f202aea97d07a0e12102556d1b32ef3ed08b36f7f9725041"),
        ("PldaRho.mlmodelc/analytics/coremldata.bin", 243, "8940ea6044dbcbefa22da8cc41e0b485e1fb5ed89aecaf37c6e0c483a97ddcd7"),
        ("PldaRho.mlmodelc/weights/weight.bin", 200_192, "80f7d229202636d372428c90596f11a91545f07da77259f07153aaf225914a36"),
        ("FBank.mlmodelc/coremldata.bin", 853, "57ac436bb0671cbb5527a339134d695f752eb77f7a18966b93c6835335595759"),
        ("FBank.mlmodelc/metadata.json", 3409, "2623785f5d186893b82d01e84aa33a7704ef763c3309e02055f22dc9d871ce9a"),
        ("FBank.mlmodelc/model.mil", 15_667, "27aaeb21569e81bdbe2eef87789f50a37cfea800039bd134448a9417de2f30ed"),
        ("FBank.mlmodelc/analytics/coremldata.bin", 243, "0e8bd3a8b82ac123580989f490e4d9245127c535857630b543311268accc3f0a"),
        ("FBank.mlmodelc/weights/weight.bin", 1_776_896, "9e83fdd3ea78064b078069e4d9141603c61c47a27fd19e7e3142ff7476f8db36"),
        ("plda-parameters.json", 89_416, "38ee28d4269c076cef254ee760bbd811f0738a92e0f01f9699ad372828c5de8f"),
    ].map { path, size, sha256 in
        SpeechModelFile(
            path: "speaker-diarization/\(path)",
            url: URL(string: "https://huggingface.co/FluidInference/speaker-diarization-coreml/resolve/\(voicesRevision)/\(path)")!,
            size: size,
            sha256: sha256
        )
    })

    /// Whisper: one model writes what is said, and one finds when someone talks.
    static let transcription = SpeechModel(files: [writer, detector])

    /// Which writer it is, for what is kept of its work.
    static var writerVersion: String { writer.sha256 }
    static func writer(in folder: URL) -> URL { folder.appending(path: writer.path) }
    static func detector(in folder: URL) -> URL { folder.appending(path: detector.path) }

    /// The files that are not in the folder yet. Only one that passed its checksum is ever there, so
    /// its size is enough here.
    func missing(in folder: URL) -> [SpeechModelFile] {
        files.filter { file in
            (try? folder.appending(path: file.path).resourceValues(forKeys: [.fileSizeKey]).fileSize).map(Int64.init) != file.size
        }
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

/// The speech models on this device: downloaded only when the person asks, each file checked against
/// its checksum before it is used, and removed when they ask.
@MainActor
@Observable
final class SpeechModelStore {
    enum State: Equatable, Sendable {
        case missing
        case downloading(Double)
        case ready
        case failed(String)
    }

    private(set) var state: State
    let model: SpeechModel
    /// The small models that tell voices apart, which work with these or without them.
    let voices: SpeechModelStore?
    @ObservationIgnored let folder: URL
    /// Where the transcripts begun with these models are.
    @ObservationIgnored private let drafts: URL
    @ObservationIgnored private var task: Task<Void, Never>?

    /// Whether it may also come over a mobile or metered network.
    var mobileData = true { didSet { voices?.mobileData = mobileData } }
    @ObservationIgnored private let configuration: URLSessionConfiguration
    @ObservationIgnored private lazy var downloader = Downloader(folder: folder, configuration: configuration)

    /// The usual session keeps no cookies and nothing of the requests.
    init(model: SpeechModel = .transcription, folder: URL, drafts: URL = SpeechDraft.folder, configuration: URLSessionConfiguration = .ephemeral, voices: SpeechModelStore? = nil) {
        self.model = model
        self.voices = voices
        self.folder = folder
        self.drafts = drafts
        self.configuration = configuration
        state = model.missing(in: folder).isEmpty ? .ready : .missing
    }

    var isBusy: Bool {
        switch state {
        case .downloading: true
        default: false
        }
    }

    /// Brings these models, and the small ones they work with.
    func download() {
        voices?.download()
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

    func cancel() {
        task?.cancel()
        if case .failed = state { state = .missing }
    }

    /// Waits for the download under way, if any, or until the task that asks is cancelled.
    func wait() async {
        while isBusy, !Task.isCancelled { try? await Task.sleep(for: .milliseconds(200)) }
    }

    /// The folder of the models once they are here, after the download under way; `nil` without them.
    func ready() async -> URL? {
        await wait()
        return state == .ready ? folder : nil
    }

    func remove() throws {
        guard !isBusy else { return }
        for file in model.files {
            let url = folder.appending(path: file.path)
            if FileManager.default.fileExists(atPath: url.path) { try FileManager.default.removeItem(at: url) }
        }
        if model != .voices { SpeechDraft.removeAll(drafts) }
        state = .missing
    }

    /// Brings the files that are not here. One that came stays, so a download that stops goes on from
    /// the next file.
    private func fetch() async throws {
        // The large one last: what is left then comes while the app sleeps.
        let missing = model.missing(in: folder).sorted { $0.size < $1.size }
        let total = Double(max(missing.reduce(0) { $0 + $1.size }, 1))
        var done: Int64 = 0
        for file in missing {
            try Task.checkCancellation()
            let partial = Downloader.partial(file.path, in: folder)
            let before = done
            if !FileManager.default.fileExists(atPath: partial.path) {
                try await downloader.download(file, mobileData: mobileData) { [weak self] bytes in
                    Task { @MainActor in
                        guard let self, case .downloading(let shown) = self.state else { return }
                        self.state = .downloading(min(max(Double(before + bytes) / total, shown), 1))
                    }
                }
            }
            // Whatever is wrong with it, it is downloaded again.
            defer { try? FileManager.default.removeItem(at: partial) }
            guard try await Self.sha256(of: partial) == file.sha256 else { throw SpeechModelError.wrongFile }
            try Task.checkCancellation()
            let location = folder.appending(path: file.path)
            try? FileManager.default.removeItem(at: location)
            try FileManager.default.moveItem(at: partial, to: location)
            done += file.size
        }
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

/// Brings one file at a time. With a background session the system goes on while the app sleeps, and
/// hands over what came since when the app is back.
private final class Downloader: NSObject, URLSessionDownloadDelegate, Sendable {
    private struct Waiting {
        var task: Int
        var progress: @Sendable (Int64) -> Void
        var done: CheckedContinuation<Void, any Error>
    }

    private struct State {
        var session: URLSession?
        var waiting: Waiting?
        /// Why the file that just came is of no use, until its task ends.
        var problem: (any Error)?
    }

    private let folder: URL
    private let state = Mutex(State())

    init(folder: URL, configuration: URLSessionConfiguration) {
        self.folder = folder
        super.init()
        let session = URLSession(configuration: configuration, delegate: self, delegateQueue: nil)
        state.withLock { $0.session = session }
    }

    /// Where a file waits for its checksum.
    static func partial(_ path: String, in folder: URL) -> URL { folder.appending(path: path + ".download") }

    func download(_ file: SpeechModelFile, mobileData: Bool, progress: @escaping @Sendable (Int64) -> Void) async throws {
        guard let session = state.withLock({ $0.session }) else { return }
        let place = Self.partial(file.path, in: folder)
        var running: URLSessionDownloadTask?
        for case let task as URLSessionDownloadTask in await session.allTasks {
            // The system still has it from before the app was closed.
            if task.taskDescription == file.path, task.state == .running, task.originalRequest?.url == file.url, task.originalRequest?.allowsExpensiveNetworkAccess == mobileData {
                running = task
            } else { task.cancel() }
        }
        let task: URLSessionDownloadTask
        if let running { task = running } else {
            // It may have come meanwhile.
            if FileManager.default.fileExists(atPath: place.path) { return }
            var request = URLRequest(url: file.url)
            request.allowsExpensiveNetworkAccess = mobileData
            request.allowsConstrainedNetworkAccess = mobileData
            task = session.downloadTask(with: request)
            task.taskDescription = file.path
            task.countOfBytesClientExpectsToReceive = file.size
        }
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                state.withLock { $0.waiting = Waiting(task: task.taskIdentifier, progress: progress, done: continuation) }
                // One found running may have ended before anyone waited for it.
                if task.state == .completed { finish(task, task.error) } else { task.resume() }
            }
        } onCancel: {
            task.cancel()
        }
    }

    /// Only for the task someone waits for: one given up before may end after it began.
    private func finish(_ task: URLSessionTask, _ error: (any Error)?) {
        let (waiting, problem) = state.withLock { state in
            guard state.waiting?.task == task.taskIdentifier else { return (nil as Waiting?, nil as (any Error)?) }
            defer { state.waiting = nil; state.problem = nil }
            return (state.waiting, state.problem)
        }
        if let error = error ?? problem { waiting?.done.resume(throwing: error) } else { waiting?.done.resume() }
    }

    func urlSession(_ session: URLSession, downloadTask task: URLSessionDownloadTask, didWriteData _: Int64, totalBytesWritten: Int64, totalBytesExpectedToWrite _: Int64) {
        state.withLock { $0.waiting?.task == task.taskIdentifier ? $0.waiting?.progress : nil }?(totalBytesWritten)
    }

    func urlSession(_ session: URLSession, downloadTask task: URLSessionDownloadTask, didFinishDownloadingTo location: URL) {
        guard let file = task.taskDescription else { return }
        do {
            if let status = (task.response as? HTTPURLResponse)?.statusCode, status != 200 { throw SpeechModelError.badResponse(status) }
            // The system deletes its file when this returns.
            let place = Self.partial(file, in: folder)
            try FileManager.default.createDirectory(at: place.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? FileManager.default.removeItem(at: place)
            try FileManager.default.moveItem(at: location, to: place)
        } catch { state.withLock { if $0.waiting?.task == task.taskIdentifier { $0.problem = error } } }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
        finish(task, error)
    }
}
