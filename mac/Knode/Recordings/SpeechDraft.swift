import CryptoKit
import Foundation

/// The words written so far of a recording, piece by piece, so that one cut short by quitting, or by
/// leaving the app on iPhone, goes on where it was. It is deleted once the transcript is done.
struct SpeechDraft {
    static let folder = URL.cachesDirectory.appending(path: "Knode Transcripts", directoryHint: .isDirectory)
    /// Moves when pieces are cut or written in another way: those of before do not fit then.
    private static let version = "1 \(SpeechModel.writerVersion)"
    /// How long one that nobody came back to is kept.
    static let kept: TimeInterval = 7 * 24 * 3600

    private let url: URL?
    private var pieces: [Int: [HeardWord]] = [:]

    /// `audio` is the recording and `recipe` what else decides its words: the language and the
    /// person's own words.
    init(of audio: URL, recipe: [String], in folder: URL) {
        guard let file = try? FileHandle(forReadingFrom: audio) else { url = nil; return }
        defer { try? file.close() }
        var hash = SHA256()
        hash.update(data: (try? file.read(upToCount: 1 << 20)) ?? Data())
        hash.update(data: Data("\((try? file.seekToEnd()) ?? 0)\n\(([Self.version] + recipe).joined(separator: "\n"))".utf8))
        let name = hash.finalize().map { String(format: "%02x", $0) }.joined()
        url = folder.appending(path: "\(name).json")
        if let url, let data = try? Data(contentsOf: url) { pieces = (try? JSONDecoder().decode([Int: [HeardWord]].self, from: data)) ?? [:] }
    }

    /// The words of the piece that starts at this millisecond, once written.
    subscript(start: Int) -> [HeardWord]? { pieces[start] }

    /// Keeps the words of a piece. A draft that cannot be written only costs doing it again.
    mutating func keep(_ words: [HeardWord], at start: Int) {
        pieces[start] = words
        guard let url, let data = try? JSONEncoder().encode(pieces) else { return }
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? data.write(to: url, options: .atomic)
    }

    func remove() {
        if let url { try? FileManager.default.removeItem(at: url) }
    }

    /// Deletes the drafts nobody came back to, such as those of a deleted recording.
    static func clean(_ folder: URL = folder, now: Date = .now) {
        let files = (try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: [.contentModificationDateKey])) ?? []
        for file in files where file.pathExtension == "json" {
            guard let date = (try? file.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate else { continue }
            if now.timeIntervalSince(date) > kept { try? FileManager.default.removeItem(at: file) }
        }
    }

    /// Deletes every draft.
    static func removeAll(_ folder: URL = folder) {
        try? FileManager.default.removeItem(at: folder)
    }
}
