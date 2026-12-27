import AVFoundation
import CryptoKit
import Foundation
import KnodeCore
import UniformTypeIdentifiers

/// Something to save into a space, from the share sheet or from a picker.
enum IncomingItem: Hashable, Sendable {
    case text(String)
    case link(URL, title: String?)
    case file(URL)
}

/// Saves what comes from outside the app. Texts and links become one note; every photo, audio file
/// and video becomes its own node, as when the Mac app adds one, so it is read or transcribed later;
/// any other file is attached to the note.
struct Saver: Sendable {
    let store: SpaceStore

    /// The most a space keeps in one file.
    static let maxFileSize = 100 * 1024 * 1024

    struct Report: Sendable, Equatable {
        var nodes: [Node.ID] = []
        /// Why each item left out was left out, for people.
        var refused: [String] = []
        /// The items left out, to try again.
        var failed: [IncomingItem] = []
        /// What the person wrote is in the space.
        var savedComment = false
    }

    enum Media { case photo, recording, other }

    static func media(of url: URL) -> Media {
        guard let type = UTType(filenameExtension: url.pathExtension) else { return .other }
        if [UTType.heic, .heif, .jpeg, .png].contains(where: type.conforms(to:)) { return .photo }
        if type.conforms(to: .audio) || type.conforms(to: .movie) { return .recording }
        return .other
    }

    /// - Parameters:
    ///   - title: the title of the note; made from what is saved when empty.
    ///   - comment: what the person wrote about it, first in the note.
    ///   - project: the project it becomes part of.
    func save(_ items: [IncomingItem], title: String = "", comment: String = "", project: Node.ID? = nil) async -> Report {
        var report = Report()
        var texts: [String] = []
        var links: [(url: URL, title: String?)] = []
        var files: [URL] = []
        var media: [(URL, Media)] = []
        for item in items {
            switch item {
            case .text(let text):
                let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
                if !text.isEmpty { texts.append(text) }
            case .link(let url, let title): links.append((url, title))
            case .file(let url):
                let kind = Self.media(of: url)
                if kind == .other { files.append(url) } else { media.append((url, kind)) }
            }
        }
        // Safari shares the address of a page as its text too.
        texts.removeAll { text in links.contains { $0.url.absoluteString == text } }

        var comment = comment.trimmingCharacters(in: .whitespacesAndNewlines)
        let title = title.trimmingCharacters(in: .whitespacesAndNewlines)
        if !texts.isEmpty || !links.isEmpty || !files.isEmpty || (media.isEmpty && !comment.isEmpty) {
            do {
                let id = try await saveNote(title: title, comment: comment, texts: texts, links: links, files: files, project: project, refused: &report.refused)
                report.failed += id.failed.map(IncomingItem.file)
                if let node = id.node {
                    report.nodes.append(node)
                    comment = ""
                }
            } catch {
                report.refused.append(error.localizedDescription)
                report.failed += texts.map(IncomingItem.text) + links.map { IncomingItem.link($0.url, title: $0.title) } + files.map(IncomingItem.file)
            }
        }
        for (url, kind) in media {
            do {
                let own = media.count == 1 && report.nodes.isEmpty ? title : ""
                let id = switch kind {
                case .photo: try await savePhoto(url, title: own, project: project)
                default: try await saveRecording(url, title: own, project: project)
                }
                report.nodes.append(id)
                // On the first one that is saved. If it cannot be written there, the next takes it.
                if !comment.isEmpty, let body = try? await store.node(id).body,
                   (try? await store.update(id, body: comment + "\n\n" + body)) != nil { comment = "" }
            } catch {
                report.refused.append("\(url.lastPathComponent): \(error.localizedDescription)")
                report.failed.append(.file(url))
            }
        }
        report.savedComment = comment.isEmpty
        if !comment.isEmpty, !report.nodes.isEmpty { report.refused.append(String(localized: "Your words could not be saved with it. They are still here.")) }
        return report
    }

    private func saveNote(
        title: String, comment: String, texts: [String], links: [(url: URL, title: String?)], files: [URL],
        project: Node.ID?, refused: inout [String]
    ) async throws -> (node: Node.ID?, failed: [URL]) {
        var failed: [URL] = []
        var reasons: [String] = []
        // Before the note is made: a file that is too large leaves no empty note behind.
        let files = files.filter { file in
            do { try Self.checkSize(of: file); return true } catch {
                // It names the file.
                reasons.append(error.localizedDescription)
                failed.append(file)
                return false
            }
        }
        refused += reasons
        var parts = comment.isEmpty ? [] : [comment]
        parts += texts
        parts += links.map { link in
            let name = SpaceStore.linkable(link.title ?? "")
            return name.isEmpty ? "<\(link.url.absoluteString)>" : "[\(name)](\(link.url.absoluteString))"
        }
        guard !parts.isEmpty || !files.isEmpty else { return (nil, failed) }
        let made = [title, links.first?.title ?? "", links.first?.url.host() ?? "", files.first?.deletingPathExtension().lastPathComponent ?? "", Self.title(from: texts.first ?? comment)]
            .first { !$0.isEmpty } ?? Self.untitled
        let node = try await store.create(title: made, body: parts.joined(separator: "\n\n"), source: links.first?.url.absoluteString)
        for file in files {
            do {
                let attached = try await store.attach(file, to: node.id)
                parts.append("![[\(attached.name)]]")
            } catch {
                refused.append("\(file.lastPathComponent): \(error.localizedDescription)")
                failed.append(file)
            }
        }
        // The note is there: what fails from here on is said, and never saves it a second time.
        do {
            if !files.isEmpty { try await store.update(node.id, body: parts.joined(separator: "\n\n")) }
            if let project { try await store.addToProject(node.id, project: project) }
        } catch { refused.append(error.localizedDescription) }
        return (node.id, failed)
    }

    func savePhoto(_ url: URL, title: String = "", project: Node.ID? = nil) async throws -> Node.ID {
        try Self.checkSize(of: url)
        let metadata = (PhotoMetadataReader.read(url) ?? PhotoMetadataDraft()).core
        let photo = NewPhoto(title: title, path: url.path(percentEncoded: false), project: project, metadata: metadata)
        let author = store.author
        return try await store.run { try $0.createPhoto(photo: photo, by: author).id }
    }

    private func saveRecording(_ url: URL, title: String, project: Node.ID?) async throws -> Node.ID {
        let key = try Self.key(of: url)
        let asset = AVURLAsset(url: url)
        let seconds = (try? await asset.load(.duration)).flatMap { $0.isNumeric ? $0.seconds : nil } ?? 0
        var started = (try? url.resourceValues(forKeys: [.creationDateKey]))?.creationDate ?? .now
        if let item = try? await asset.load(.creationDate), let date = try? await item.load(.dateValue) { started = date }
        var audio = url
        var original: String?
        defer { if original != nil { try? FileManager.default.removeItem(at: audio) } }
        if try Self.size(of: url) > Self.maxFileSize {
            // Too large to keep whole: its sound is kept, and what is said in it.
            audio = try await AudioFiles.compact(url, under: Self.maxFileSize)
            original = url.lastPathComponent
            try Self.checkSize(of: audio)
        }
        let recording = NewRecording(
            kind: .recording, title: title.isEmpty ? url.deletingPathExtension().lastPathComponent : title,
            startedAt: started.unixMilliseconds, endedAt: started.addingTimeInterval(max(seconds, 0)).unixMilliseconds,
            project: project, audio: [AudioInput(path: audio.path(percentEncoded: false), track: .mixed)],
            key: key, app: nil, summaries: false, original: original
        )
        let author = store.author
        return try await store.run { try $0.createRecording(recording: recording, by: author).id }
    }

    // MARK: Helpers

    static var untitled: String { String(localized: "Untitled") }

    /// A title from the first line of a text, without Markdown markers, cut at a word.
    static func title(from text: String) -> String {
        let line = text.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespaces) }.first { !$0.isEmpty } ?? ""
        var clean = line.drop { "#>-*+ ".contains($0) }
        for box in ["[ ] ", "[x] "] where clean.hasPrefix(box) { clean = clean.dropFirst(box.count) }
        let plain = String(clean).replacing("**", with: "").replacing("[[", with: "").replacing("]]", with: "").replacing("`", with: "")
        guard plain.count > 80 else { return plain }
        let cut = plain.prefix(80)
        return (cut.lastIndex(of: " ").map { String(cut[..<$0]) } ?? String(cut)) + "…"
    }

    private static func size(of url: URL) throws -> Int {
        try url.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0
    }

    static func checkSize(of url: URL) throws {
        if try size(of: url) > maxFileSize { throw StoreError.tooLarge(url.lastPathComponent) }
    }

    /// The key the Mac app gives an added file too, so the same file added twice is kept once.
    private static func key(of url: URL) throws -> String {
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        var hasher = SHA256()
        while let chunk = try handle.read(upToCount: 1 << 20), !chunk.isEmpty { hasher.update(data: chunk) }
        return "sha256:" + hasher.finalize().map { String(format: "%02x", $0) }.joined()
    }
}

enum AudioFiles {
    /// The sound of a file as an `.m4a` smaller than `limit`, in a temporary file the caller removes.
    /// AAC, which is what this app records, is kept as it is; the rest, and what is still too
    /// large, is written again at the best rate that fits.
    static func compact(_ url: URL, under limit: Int) async throws -> URL {
        for preset in [AVAssetExportPresetPassthrough, AVAssetExportPresetAppleM4A] {
            guard let file = try? await export(url, preset: preset) else { continue }
            if (try? file.resourceValues(forKeys: [.fileSizeKey]).fileSize).flatMap({ $0 }) ?? .max <= limit { return file }
            try? FileManager.default.removeItem(at: file)
        }
        let seconds = try await AVURLAsset(url: url).load(.duration).seconds
        // Speech stays clear from 12 kbit/s up; the container takes some room of its own.
        let rate = max(12_000, min(48_000, Int(Double(limit - 65_536) * 8 * 0.9 / max(seconds, 1))))
        return try await speech(url, bitRate: rate)
    }

    /// Mono AAC at 16 kHz, a buffer at a time.
    static func speech(_ url: URL, bitRate: Int) async throws -> URL {
        let output = FileManager.default.temporaryDirectory.appending(path: "\(UUID().uuidString).m4a")
        do {
            try await Task.detached {
                let asset = AVURLAsset(url: url)
                guard let track = try await asset.loadTracks(withMediaType: .audio).first else { throw StoreError.other(url.lastPathComponent) }
                let reader = try AVAssetReader(asset: asset)
                let source = AVAssetReaderTrackOutput(track: track, outputSettings: [
                    AVFormatIDKey: kAudioFormatLinearPCM, AVSampleRateKey: 16_000, AVNumberOfChannelsKey: 1,
                    AVLinearPCMBitDepthKey: 16, AVLinearPCMIsFloatKey: false, AVLinearPCMIsBigEndianKey: false, AVLinearPCMIsNonInterleaved: false,
                ])
                reader.add(source)
                guard let format = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16_000, channels: 1, interleaved: true) else { throw StoreError.other(url.lastPathComponent) }
                let file = try AVAudioFile(forWriting: output, settings: [
                    AVFormatIDKey: kAudioFormatMPEG4AAC, AVSampleRateKey: 16_000, AVNumberOfChannelsKey: 1, AVEncoderBitRateKey: bitRate,
                ], commonFormat: .pcmFormatInt16, interleaved: true)
                defer { file.close() }
                guard reader.startReading() else { throw reader.error ?? StoreError.other(url.lastPathComponent) }
                while let sample = source.copyNextSampleBuffer() {
                    let frames = AVAudioFrameCount(CMSampleBufferGetNumSamples(sample))
                    guard frames > 0, let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: frames) else { continue }
                    buffer.frameLength = frames
                    guard CMSampleBufferCopyPCMDataIntoAudioBufferList(sample, at: 0, frameCount: Int32(frames), into: buffer.mutableAudioBufferList) == noErr else { continue }
                    try file.write(from: buffer)
                }
                if reader.status == .failed { throw reader.error ?? StoreError.other(url.lastPathComponent) }
            }.value
        } catch {
            try? FileManager.default.removeItem(at: output)
            throw error
        }
        return output
    }

    /// The sound of an audio or video file as an `.m4a`, in a temporary file the caller removes.
    static func exportM4A(_ url: URL) async throws -> URL { try await export(url, preset: AVAssetExportPresetAppleM4A) }

    private static func export(_ url: URL, preset: String) async throws -> URL {
        let output = FileManager.default.temporaryDirectory.appending(path: "\(UUID().uuidString).m4a")
        guard let session = AVAssetExportSession(asset: AVURLAsset(url: url), presetName: preset) else {
            throw StoreError.other(url.lastPathComponent)
        }
        do { try await session.export(to: output, as: .m4a) } catch {
            try? FileManager.default.removeItem(at: output)
            throw error
        }
        return output
    }

}
