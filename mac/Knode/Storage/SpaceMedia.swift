import AVFoundation
import Foundation
import ImageIO
import KnodeCore
import Observation
import UniformTypeIdentifiers

/// What to keep of a photo, video or audio file besides the original.
enum MediaKeep: String, Hashable, Sendable {
    /// A smaller copy in its place.
    case smaller
    /// Only the text read in it.
    case text
}

/// A photo, video or audio file of a space: `storage.files`.
struct MediaFile: Hashable, Sendable, Decodable, Identifiable {
    var node: Node.ID
    var title: String
    var name: String
    /// The hash of its bytes: a choice is about this file, not another that takes its name.
    var hash: String
    var size: Int64
    var mediaType: String
    var addedBy: String
    var hasText: Bool
    var isSmaller: Bool

    var id: String { "\(node)/\(name)" }
}

/// A file that was not kept and can still be put back: `storage.discarded`.
struct DiscardedMedia: Hashable, Sendable, Decodable, Identifiable {
    var node: Node.ID
    var title: String
    var name: String
    var hash: String
    var size: Int64
    /// When it is freed, in Unix milliseconds.
    var until: Int64

    var id: String { "\(node)/\(name)/\(hash)" }
}

/// Choosing what a space keeps of its media (`PROTOCOL.md`, "Storage").
protocol SpaceMediaStore: Sendable {
    func mediaFiles(in space: Space.ID) async throws -> [MediaFile]
    /// Keeps `copy` in place of the file, or only its text. Returns the bytes that will be freed.
    func keep(_ keep: MediaKeep, of file: MediaFile, copy: URL?, in space: Space.ID) async throws -> Int64
    func restoreMedia(_ file: DiscardedMedia, in space: Space.ID) async throws
    func discardedMedia(in space: Space.ID) async throws -> [DiscardedMedia]
    /// Frees every discarded or removed file now.
    func freeMedia(in space: Space.ID) async throws -> Int64
    func attachmentURL(named name: String, of node: Node.ID, in space: Space.ID) async throws -> URL?
}

/// Makes the smaller copy of a media file, on this Mac.
protocol MediaShrinking: Sendable {
    /// The copy, in `folder`. The file has no extension in a space, so its name says what it is.
    func shrink(_ url: URL, named name: String, mediaType: String, into folder: URL) async throws -> URL
}

enum MediaShrinkError: Error, LocalizedError {
    case unreadable(String)
    /// A smaller copy would be one still picture of several: an animation or pages.
    case severalImages(String)
    /// A smaller copy would have no transparency.
    case transparent(String)

    var errorDescription: String? {
        switch self {
        case .unreadable(let name): String(localized: "\(name) could not be read to make a smaller copy.")
        case .severalImages(let name): String(localized: "\(name) is animated or has several pages, which a smaller copy would lose.")
        case .transparent(let name): String(localized: "\(name) has transparent parts, which a smaller copy would lose.")
        }
    }
}

/// Photos at 2048 pixels on their long side (not those that are animated, have several pages or have
/// transparent parts: the copy would lose them), video at 960 x 540, audio as mono AAC at 64 kbit/s.
struct MediaShrinker: MediaShrinking {
    static let longSide = 2048

    func shrink(_ url: URL, named name: String, mediaType: String, into folder: URL) async throws -> URL {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let link = folder.appending(path: "original-\((name as NSString).lastPathComponent)")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: url)
        if mediaType.hasPrefix("image/") { return try Self.photo(link, named: name, into: folder) }
        if mediaType.hasPrefix("video/") { return try await Self.video(link, named: name, into: folder) }
        return try await AACAudioExtractor().extractAudio(from: link, named: (name as NSString).deletingPathExtension, into: folder)
    }

    private static func photo(_ url: URL, named name: String, into folder: URL) throws -> URL {
        guard let source = CGImageSourceCreateWithURL(url as CFURL, nil), CGImageSourceGetCount(source) > 0 else { throw MediaShrinkError.unreadable(name) }
        guard CGImageSourceGetCount(source) == 1 else { throw MediaShrinkError.severalImages(name) }
        if try hasTransparentParts(source, named: name) { throw MediaShrinkError.transparent(name) }
        let isHEIC = CGImageSourceGetType(source).flatMap { UTType($0 as String) }.map { $0.conforms(to: .heic) || $0.conforms(to: .heif) } ?? false
        let stem = (name as NSString).deletingPathExtension
        let old = (name as NSString).pathExtension
        // The same extension when the type stays, so the copy takes the file's name.
        let kept = isHEIC ? ["heic", "heif"].contains(old.lowercased()) : ["jpg", "jpeg"].contains(old.lowercased())
        let copy = folder.appending(path: "\(stem).\(kept ? old : isHEIC ? "heic" : "jpg")")
        guard let destination = CGImageDestinationCreateWithURL(copy as CFURL, (isHEIC ? UTType.heic : .jpeg).identifier as CFString, 1, nil) else {
            throw MediaShrinkError.unreadable(name)
        }
        // From the source, so the date, the camera and which way is up go along.
        CGImageDestinationAddImageFromSource(destination, source, 0, [
            kCGImageDestinationImageMaxPixelSize: longSide,
            kCGImageDestinationLossyCompressionQuality: 0.7,
        ] as CFDictionary)
        guard CGImageDestinationFinalize(destination) else { throw MediaShrinkError.unreadable(name) }
        return copy
    }

    /// Whether any pixel lets something through. Many pictures, such as screenshots, have an alpha
    /// channel and are opaque.
    private static func hasTransparentParts(_ source: CGImageSource, named name: String) throws -> Bool {
        let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any]
        guard properties?[kCGImagePropertyHasAlpha] as? Bool == true else { return false }
        guard let image = CGImageSourceCreateImageAtIndex(source, 0, nil),
              let context = CGContext(data: nil, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: image.width,
                                      space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.alphaOnly.rawValue)
        else { throw MediaShrinkError.unreadable(name) }
        context.setBlendMode(.copy)
        context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        guard let data = context.data else { throw MediaShrinkError.unreadable(name) }
        for row in 0..<image.height {
            let pixels = UnsafeRawBufferPointer(start: data + row * context.bytesPerRow, count: image.width)
            if pixels.contains(where: { $0 < 255 }) { return true }
        }
        return false
    }

    private static func video(_ url: URL, named name: String, into folder: URL) async throws -> URL {
        let old = (name as NSString).pathExtension
        let isMovie = old.lowercased() == "mov"
        let copy = folder.appending(path: "\((name as NSString).deletingPathExtension).\(isMovie || ["mp4", "m4v"].contains(old.lowercased()) ? old : "mp4")")
        guard let export = AVAssetExportSession(asset: AVURLAsset(url: url), presetName: AVAssetExportPreset960x540) else { throw MediaShrinkError.unreadable(name) }
        try await export.export(to: copy, as: isMovie ? .mov : .mp4)
        return copy
    }
}

/// Choosing what a space keeps of its photos, videos and audio, file by file or all that a source
/// added, and putting back what was not kept.
@MainActor
@Observable
final class SpaceMediaModel: Identifiable {
    struct Progress: Equatable { var done: Int; var total: Int }

    let spaceID: Space.ID
    private(set) var files: [MediaFile] = []
    private(set) var discarded: [DiscardedMedia] = []
    private(set) var isLoaded = false
    private(set) var progress: Progress?
    /// The source whose files are listed; `nil` lists all.
    var source: String? { didSet { selected = [] } }
    var selected: Set<MediaFile.ID> = []
    /// What the last change did, and what it left as it was.
    private(set) var result: String?
    var errorMessage: String?

    @ObservationIgnored private let store: any SpaceMediaStore
    @ObservationIgnored private let shrinker: any MediaShrinking
    @ObservationIgnored private let scratch: URL
    @ObservationIgnored private let didChange: @MainActor () async -> Void

    init(
        space: Space.ID, store: any SpaceMediaStore, shrinker: any MediaShrinking = MediaShrinker(),
        scratch: URL = FileManager.default.temporaryDirectory.appending(path: "Knode Shrinking", directoryHint: .isDirectory),
        didChange: @escaping @MainActor () async -> Void = {}
    ) {
        spaceID = space
        self.store = store
        self.shrinker = shrinker
        self.scratch = scratch
        self.didChange = didChange
    }

    var sources: [String] { Array(Set(files.map(\.addedBy))).sorted() }

    var listed: [MediaFile] { files.filter { source == nil || $0.addedBy == source } }

    var isBusy: Bool { progress != nil }

    /// The files a choice would change: selected, read already and, for a copy, not one yet.
    func affected(by keep: MediaKeep) -> [MediaFile] {
        listed.filter { selected.contains($0.id) && $0.hasText && (keep == .text || !$0.isSmaller) }
    }

    /// What the person confirms before anything is discarded.
    func confirmation(of keep: MediaKeep) -> String {
        let files = affected(by: keep)
        let size = StorageText.size(files.reduce(0) { $0 + $1.size })
        let what = String(localized: "\(files.count) files (\(size))")
        let effect = switch keep {
        case .smaller: String(localized: "A smaller copy takes the place of \(what). Pictures that are animated, have several pages or have transparent parts keep their original.")
        case .text: String(localized: "Only the text stays of \(what): what was read in photos, and transcripts. You will not be able to see or play them here.")
        }
        return effect + " " + String(localized: "Your own files outside Knode are not touched. You can put them back for 30 days; then they leave this space for good.")
    }

    func load() async {
        do {
            files = try await store.mediaFiles(in: spaceID)
            discarded = try await store.discardedMedia(in: spaceID)
            selected.formIntersection(files.map(\.id))
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
        isLoaded = true
    }

    func apply(_ keep: MediaKeep) async {
        guard !isBusy else { return }
        let files = affected(by: keep)
        guard !files.isEmpty else { return }
        progress = Progress(done: 0, total: files.count)
        var freed: Int64 = 0
        var left: [String] = []
        for (index, file) in files.enumerated() {
            do { freed += try await apply(keep, to: file) } catch { left.append("\(file.name): \(error.localizedDescription)") }
            progress = Progress(done: index + 1, total: files.count)
        }
        progress = nil
        let changed = files.count - left.count
        result = changed == 0 ? nil : String(localized: "\(changed) files changed. \(StorageText.size(freed)) will be freed in 30 days, or now if you choose.")
        await load()
        if !left.isEmpty {
            errorMessage = String(localized: "Left as they were: \(left.prefix(3).joined(separator: " "))")
                + (left.count > 3 ? " " + String(localized: "And \(left.count - 3) more.") : "")
        }
        await didChange()
    }

    private func apply(_ keep: MediaKeep, to file: MediaFile) async throws -> Int64 {
        guard keep == .smaller else { return try await store.keep(.text, of: file, copy: nil, in: spaceID) }
        guard let original = try await store.attachmentURL(named: file.name, of: file.node, in: spaceID) else { throw MediaShrinkError.unreadable(file.name) }
        let folder = scratch.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: folder) }
        let copy = try await shrinker.shrink(original, named: file.name, mediaType: file.mediaType, into: folder)
        return try await store.keep(.smaller, of: file, copy: copy, in: spaceID)
    }

    func restore(_ file: DiscardedMedia) async {
        do {
            try await store.restoreMedia(file, in: spaceID)
            result = String(localized: "\(file.name) is back.")
            await load()
        } catch {
            errorMessage = error.localizedDescription
        }
        await didChange()
    }

    func free() async {
        do {
            let freed = try await store.freeMedia(in: spaceID)
            result = String(localized: "\(StorageText.size(freed)) freed.")
            await load()
        } catch {
            errorMessage = error.localizedDescription
        }
        await didChange()
    }
}

// MARK: - Knode Service

extension ServiceSpaceStore: SpaceMediaStore {
    func mediaFiles(in space: Space.ID) async throws -> [MediaFile] {
        let path = try path(space)
        return try await call("storage.files", ["space": .string(path)], as: [MediaFile].self)
    }

    func keep(_ keep: MediaKeep, of file: MediaFile, copy: URL?, in space: Space.ID) async throws -> Int64 {
        let path = try path(space)
        var params: [String: JSONValue] = ["space": .string(path), "node": .string(file.node), "name": .string(file.name), "hash": .string(file.hash), "keep": .string(keep.rawValue), "by": author]
        if let copy { params["copy"] = .string(copy.path(percentEncoded: false)) }
        return try await call("storage.keep", params, as: Int64.self)
    }

    func restoreMedia(_ file: DiscardedMedia, in space: Space.ID) async throws {
        let path = try path(space)
        _ = try await call("storage.restore", ["space": .string(path), "node": .string(file.node), "name": .string(file.name), "hash": .string(file.hash), "by": author], as: Bool.self)
    }

    func discardedMedia(in space: Space.ID) async throws -> [DiscardedMedia] {
        let path = try path(space)
        return try await call("storage.discarded", ["space": .string(path)], as: [DiscardedMedia].self)
    }

    func freeMedia(in space: Space.ID) async throws -> Int64 {
        let path = try path(space)
        return try await call("storage.free", ["space": .string(path), "by": author], as: Int64.self)
    }
}

// MARK: - The core in the app

extension CoreSpaceStore: SpaceMediaStore {
    func mediaFiles(in space: Space.ID) async throws -> [MediaFile] {
        let core = try self.core(space)
        return try await run { try core.storageFiles(source: nil) }.map {
            MediaFile(node: $0.node, title: $0.title, name: $0.name, hash: $0.hash, size: Int64(clamping: $0.size), mediaType: $0.mediaType,
                      addedBy: $0.addedBy, hasText: $0.hasText, isSmaller: $0.isSmaller)
        }
    }

    func keep(_ keep: MediaKeep, of file: MediaFile, copy: URL?, in space: Space.ID) async throws -> Int64 {
        let core = try self.core(space)
        let author = author
        let freed = try await run {
            try core.storageKeep(node: file.node, name: file.name, hash: file.hash, keep: keep == .text ? .text : .smaller,
                                 copy: copy?.path(percentEncoded: false), by: author)
        }
        return Int64(clamping: freed)
    }

    func restoreMedia(_ file: DiscardedMedia, in space: Space.ID) async throws {
        let core = try self.core(space)
        let author = author
        try await run { try core.storageRestore(node: file.node, name: file.name, hash: file.hash, by: author) }
    }

    func discardedMedia(in space: Space.ID) async throws -> [DiscardedMedia] {
        let core = try self.core(space)
        return try await run { try core.storageDiscarded() }.map {
            DiscardedMedia(node: $0.node, title: $0.title, name: $0.name, hash: $0.hash, size: Int64(clamping: $0.size), until: $0.until)
        }
    }

    func freeMedia(in space: Space.ID) async throws -> Int64 {
        let core = try self.core(space)
        let author = author
        return Int64(clamping: try await run { try core.storageFree(by: author) })
    }
}

// MARK: - Whichever holds the space

extension RoutingSpaceStore: SpaceMediaStore {
    func mediaFiles(in space: Space.ID) async throws -> [MediaFile] {
        try await media(space) { try await $0.mediaFiles(in: space) }
    }

    func keep(_ keep: MediaKeep, of file: MediaFile, copy: URL?, in space: Space.ID) async throws -> Int64 {
        try await media(space) { try await $0.keep(keep, of: file, copy: copy, in: space) }
    }

    func restoreMedia(_ file: DiscardedMedia, in space: Space.ID) async throws {
        try await media(space) { try await $0.restoreMedia(file, in: space) }
    }

    func discardedMedia(in space: Space.ID) async throws -> [DiscardedMedia] {
        try await media(space) { try await $0.discardedMedia(in: space) }
    }

    func freeMedia(in space: Space.ID) async throws -> Int64 {
        try await media(space) { try await $0.freeMedia(in: space) }
    }

    private func media<T: Sendable>(_ space: Space.ID, _ work: (any SpaceMediaStore) async throws -> T) async throws -> T {
        try await route(space) { store in
            guard let store = store as? any SpaceMediaStore else {
                throw SpaceStoreError.unsupported(String(localized: "this space cannot change what it keeps of its media"))
            }
            return try await work(store)
        }
    }
}
