import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import Testing
import UniformTypeIdentifiers
@testable import Knode

/// The storage of a space in memory.
actor FakeSpaceStorage: SpaceStorage {
    var summary: StorageSummary
    var limitsSet: [Int64?] = []

    init(summary: StorageSummary) { self.summary = summary }

    func storageSummary(top: Int, in space: Space.ID) async throws -> StorageSummary {
        var s = summary
        s.largest = Array(s.largest.prefix(top))
        return s
    }

    func storageCheck(adding size: Int64, in space: Space.ID) async throws -> StorageCheck {
        let after = summary.total + size
        return StorageCheck(total: summary.total, after: after, warnAt: summary.limits.warnAt,
                            warn: summary.limits.warnAt > 0 && after > summary.limits.warnAt)
    }

    func setStorageLimits(warnAt: Int64?, in space: Space.ID) async throws -> StorageLimits {
        limitsSet.append(warnAt)
        if let warnAt { summary.limits.warnAt = warnAt }
        return summary.limits
    }

    func drop(_ name: String) {
        summary.largest.removeAll { $0.name == name }
    }
}

/// Removing attachments, in memory, telling the storage.
actor FakeAttachmentRemover: AttachmentStore {
    let storage: FakeSpaceStorage
    var removed: [(name: String, node: Node.ID)] = []

    init(storage: FakeSpaceStorage) { self.storage = storage }

    func attachments(of node: Node.ID, in space: Space.ID) async throws -> [AttachmentInfo] { [] }
    func attachFile(at url: URL, to node: Node.ID, in space: Space.ID) async throws -> AttachmentInfo { throw SpaceStoreError.unsupported("") }
    func attach(_ data: Data, named name: String, to node: Node.ID, in space: Space.ID) async throws -> AttachmentInfo { throw SpaceStoreError.unsupported("") }
    func removeAttachment(named name: String, from node: Node.ID, in space: Space.ID) async throws {
        removed.append((name, node))
        await storage.drop(name)
    }
    func attachmentURL(named name: String, of node: Node.ID, in space: Space.ID) async throws -> URL? { nil }
}

private func summary(total: Int64 = 3_000, warnAt: Int64 = 10 * 1024 * 1024 * 1024) -> StorageSummary {
    StorageSummary(
        total: total,
        kinds: StorageKinds(notes: 1_000, photos: 1_500, videos: 0, audio: 500, other: 0, deleted: 0),
        nodes: 3, files: 2, photos: 1, recordings: 1,
        sources: [StorageSource(actor: "photos-library", kind: "system", size: 1_500, files: 1)],
        largest: [
            StorageFile(node: "n1", title: "Trip", kind: "photo", name: "IMG_1.HEIC", size: 1_500, mediaType: "image/heic", addedBy: "photos-library"),
            StorageFile(node: "n2", title: "Talk", kind: "recording", name: "Talk.m4a", size: 500, mediaType: "audio/mp4", addedBy: "Ada"),
        ],
        limits: StorageLimits(maxFile: 100 * 1024 * 1024, warnAt: warnAt),
        over: false
    )
}

@MainActor
struct SpaceStorageModelTests {
    @Test func loadsSortsAndRemovesFiles() async throws {
        let storage = FakeSpaceStorage(summary: summary())
        let attachments = FakeAttachmentRemover(storage: storage)
        let shown = ShownNodes()
        let model = SpaceStorageModel(space: "space-1", storage: storage, attachments: attachments, show: { await shown.add($0) })
        await model.load()
        #expect(model.summary?.total == 3_000)
        #expect(model.kinds.map(\.name) == ["Photos", "Notes", "Audio"])
        #expect(model.canRemove)

        let file = try #require(model.summary?.largest.first)
        await model.show(file)
        #expect(await shown.nodes == ["n1"])
        await model.remove(file)
        #expect(await attachments.removed.map(\.name) == ["IMG_1.HEIC"])
        #expect(model.summary?.largest.map(\.name) == ["Talk.m4a"])
        #expect(model.errorMessage == nil)
    }

    @Test func saysWhatIsLeftOnTheServer() async throws {
        let full = CloudStorage(server: "https://cloud.example.com", space: 900, yours: 100, countsForYou: true, used: 950, limit: 1000, almostFull: true)
        #expect(full.left == 50)
        let storage = FakeSpaceStorage(summary: summary())
        let model = SpaceStorageModel(space: "space-1", storage: storage, attachments: nil, cloud: { full })
        await model.load()
        #expect(model.cloud == full)
        // What a service from before sends still reads.
        let old = Data(#"{"total":1,"after":2,"warnAt":3,"warn":false}"#.utf8)
        #expect(try JSONDecoder().decode(StorageCheck.self, from: old).pastCloud == nil)
        try Screens.render("space-storage-cloud", width: 640, height: 700) {
            KSettingsPane { SpaceStorageSection(model: model) }
        }
    }

    @Test func changesTheLimits() async throws {
        let storage = FakeSpaceStorage(summary: summary())
        let model = SpaceStorageModel(space: "space-1", storage: storage, attachments: nil)
        await model.load()
        #expect(!model.canRemove)
        await model.setWarnAt(0)
        #expect(model.summary?.limits.warnAt == 0)
        #expect(await storage.limitsSet == [0])
        #expect(SpaceStorageSection.warnOptions(current: 0).first?.title == "Never")
        #expect(SpaceStorageSection.warnOptions(current: 3).count == SpaceStorageModel.warnChoices.count + 1)
    }

    @Test func importsPastTheLimitAskFirst() async throws {
        let folder = try mediaFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let photo = folder.appending(path: "big.jpg")
        try Data(repeating: 1, count: 2_000).write(to: photo)
        let storage = FakeSpaceStorage(summary: summary(total: 3_000, warnAt: 4_000))
        let importer = MediaImporter(store: FakeMediaStore(), storage: storage, inspector: FakeInspector(), extractor: FakeExtractor(size: 1), limit: 100_000, scratch: folder.appending(path: "scratch"))
        let warning = try #require(await importer.largeImportWarning(for: [photo], in: "space-1"))
        #expect(warning.contains("past its limit"))
        let small = folder.appending(path: "small.jpg")
        try Data(repeating: 1, count: 10).write(to: small)
        #expect(await importer.largeImportWarning(for: [small], in: "space-1") == nil)
        // A store that cannot tell never warns.
        let plain = MediaImporter(store: FakeMediaStore(), limit: 100_000, scratch: folder.appending(path: "scratch"))
        #expect(await plain.largeImportWarning(for: [photo], in: "space-1") == nil)
    }
}

actor ShownNodes {
    var nodes: [Node.ID] = []
    func add(_ id: Node.ID) { nodes.append(id) }
}

// MARK: What a space keeps

/// The media of a space in memory.
actor FakeMediaKeeper: SpaceMediaStore {
    var files: [MediaFile]
    var discarded: [DiscardedMedia] = []
    var copies: [String: Int] = [:]
    var freed = false

    init(files: [MediaFile]) { self.files = files }

    func mediaFiles(in space: Space.ID) async throws -> [MediaFile] { files }

    func keep(_ keep: MediaKeep, of file: MediaFile, copy: URL?, in space: Space.ID) async throws -> Int64 {
        guard let index = files.firstIndex(where: { $0.id == file.id }) else { throw SpaceStoreError.unsupported("gone") }
        discarded.append(DiscardedMedia(node: file.node, title: file.title, name: file.name, hash: file.hash, size: file.size, until: 1_800_000_000_000))
        guard keep == .smaller else { files.remove(at: index); return file.size }
        let size = try Data(contentsOf: #require(copy)).count
        copies[file.name] = size
        files[index].isSmaller = true
        files[index].size = Int64(size)
        return file.size - Int64(size)
    }

    func restoreMedia(_ file: DiscardedMedia, in space: Space.ID) async throws { discarded.removeAll { $0.id == file.id } }
    func discardedMedia(in space: Space.ID) async throws -> [DiscardedMedia] { discarded }
    func freeMedia(in space: Space.ID) async throws -> Int64 { discarded = []; freed = true; return 100 }
    func attachmentURL(named name: String, of node: Node.ID, in space: Space.ID) async throws -> URL? { URL(filePath: "/tmp/\(name)") }
}

private struct FakeShrinker: MediaShrinking {
    func shrink(_ url: URL, named name: String, mediaType: String, into folder: URL) async throws -> URL {
        if name == "broken.mov" { throw MediaShrinkError.unreadable(name) }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let copy = folder.appending(path: name)
        try Data(repeating: 1, count: 10).write(to: copy)
        return copy
    }
}

private func mediaFiles() -> [MediaFile] {
    [
        MediaFile(node: "n1", title: "Whiteboard", name: "IMG_1.HEIC", hash: "h1", size: 4_200_000, mediaType: "image/heic", addedBy: "photos-library", hasText: true, isSmaller: false),
        MediaFile(node: "n2", title: "Demo", name: "broken.mov", hash: "h2", size: 88_000_000, mediaType: "video/quicktime", addedBy: "photos-library", hasText: true, isSmaller: false),
        MediaFile(node: "n3", title: "Talk with Grace", name: "Talk.m4a", hash: "h3", size: 14_000_000, mediaType: "audio/mp4", addedBy: "voice-memos", hasText: true, isSmaller: true),
        MediaFile(node: "n4", title: "Not read", name: "IMG_2.HEIC", hash: "h4", size: 3_000_000, mediaType: "image/heic", addedBy: "Ada", hasText: false, isSmaller: false),
    ]
}

@MainActor
struct SpaceMediaTests {
    private func model(_ store: FakeMediaKeeper) -> SpaceMediaModel {
        SpaceMediaModel(space: "space-1", store: store, shrinker: FakeShrinker(),
                        scratch: FileManager.default.temporaryDirectory.appending(path: "knode-shrink-\(UUID().uuidString)", directoryHint: .isDirectory))
    }

    @Test func aChoiceTouchesOnlyTheFilesPickedAndReadAlready() async {
        let model = model(FakeMediaKeeper(files: mediaFiles()))
        await model.load()
        #expect(model.sources == ["Ada", "photos-library", "voice-memos"])
        model.selected = Set(model.files.map(\.id))
        #expect(model.affected(by: .text).map(\.node) == ["n1", "n2", "n3"], "A photo not read yet keeps its original.")
        #expect(model.affected(by: .smaller).map(\.node) == ["n1", "n2"], "A smaller copy is not made of a smaller copy.")
        let message = model.confirmation(of: .text)
        #expect(message.contains("3 files") && message.contains("30 days") && message.contains("not touched"))
        #expect(model.confirmation(of: .smaller).contains("keep their original"))
        model.source = "photos-library"
        #expect(model.selected.isEmpty, "What is not on the list is never selected.")
        #expect(model.listed.map(\.node) == ["n1", "n2"])
    }

    @Test func appliesTheChoiceSaysWhatItLeftAndPutsFilesBack() async throws {
        let store = FakeMediaKeeper(files: mediaFiles())
        let model = model(store)
        await model.load()
        model.source = "photos-library"
        model.selected = Set(model.listed.map(\.id))
        await model.apply(.smaller)
        #expect(await store.copies == ["IMG_1.HEIC": 10])
        #expect(model.result?.contains("1 file changed") == true)
        #expect(model.errorMessage?.contains("broken.mov") == true)
        #expect(!model.isBusy)

        let waiting = try #require(model.discarded.first)
        await model.restore(waiting)
        #expect(model.discarded.isEmpty)
        #expect(await !store.freed, "Nothing is freed unless the person asks.")
        await model.free()
        #expect(await store.freed)
    }

    @Test func makesSmallerCopiesWithTheirNamesAndDates() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "knode-shrink-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        // A noisy 3000 x 1500 JPEG with a date, with no extension, as a space keeps it.
        let blob = folder.appending(path: "blob")
        var pixels = [UInt8](repeating: 0, count: 3000 * 1500 * 4)
        var seed: UInt32 = 7
        for index in pixels.indices { seed = seed &* 1_664_525 &+ 1_013_904_223; pixels[index] = UInt8(truncatingIfNeeded: seed >> 24) }
        let context = try #require(CGContext(data: &pixels, width: 3000, height: 1500, bitsPerComponent: 8, bytesPerRow: 12_000,
                                             space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        let image = try #require(context.makeImage())
        let destination = try #require(CGImageDestinationCreateWithURL(blob as CFURL, "public.jpeg" as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, [kCGImagePropertyExifDictionary: [kCGImagePropertyExifDateTimeOriginal: "2026:01:02 03:04:05"]] as CFDictionary)
        #expect(CGImageDestinationFinalize(destination))
        let before = try Data(contentsOf: blob)

        let copy = try await MediaShrinker().shrink(blob, named: "Board.JPG", mediaType: "image/jpeg", into: folder.appending(path: "out", directoryHint: .isDirectory))
        #expect(copy.lastPathComponent == "Board.JPG")
        let source = try #require(CGImageSourceCreateWithURL(copy as CFURL, nil))
        let properties = try #require(CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any])
        #expect(properties[kCGImagePropertyPixelWidth] as? Int == 2048)
        #expect((properties[kCGImagePropertyExifDictionary] as? [CFString: Any])?[kCGImagePropertyExifDateTimeOriginal] as? String == "2026:01:02 03:04:05")
        #expect(try Data(contentsOf: copy).count < before.count)
        #expect(try Data(contentsOf: blob) == before, "The file it reads is not changed.")
    }

    /// Pictures drawn in `images`, each filled with a colour, as a file of `type`.
    private static func picture(_ type: UTType, alpha: [CGFloat], in folder: URL) throws -> URL {
        let file = folder.appending(path: UUID().uuidString)
        let destination = try #require(CGImageDestinationCreateWithURL(file as CFURL, type.identifier as CFString, alpha.count, nil))
        for (index, alpha) in alpha.enumerated() {
            let context = try #require(CGContext(data: nil, width: 64, height: 64, bitsPerComponent: 8, bytesPerRow: 0,
                                                 space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
            context.setFillColor(CGColor(red: 1, green: CGFloat(index) / 4, blue: 0, alpha: 1))
            context.fill(CGRect(x: 0, y: 0, width: 64, height: 64))
            context.clear(CGRect(x: 3, y: 3, width: 1, height: 1))
            context.setFillColor(CGColor(red: 1, green: 0, blue: 0, alpha: alpha))
            context.fill(CGRect(x: 3, y: 3, width: 1, height: 1))
            CGImageDestinationAddImage(destination, try #require(context.makeImage()), nil)
        }
        #expect(CGImageDestinationFinalize(destination))
        return file
    }

    @Test func makesNoCopyThatWouldLoseAnimationPagesOrTransparency() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "knode-shrink-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        func shrink(_ type: UTType, _ alpha: [CGFloat]) async throws -> URL {
            let name = "Picture.\(type.preferredFilenameExtension ?? "")"
            return try await MediaShrinker().shrink(try Self.picture(type, alpha: alpha, in: folder), named: name, mediaType: type.preferredMIMEType ?? "image/png",
                                                    into: folder.appending(path: UUID().uuidString, directoryHint: .isDirectory))
        }
        for (type, alpha, says) in [(UTType.gif, [1, 1, 1], "animated"), (.tiff, [1, 1], "pages"), (.png, [0], "transparent"), (.png, [0.5], "transparent")] as [(UTType, [CGFloat], String)] {
            await #expect { _ = try await shrink(type, alpha) } throws: { $0.localizedDescription.contains(says) }
        }
        // A screenshot has an alpha channel and nothing transparent.
        #expect(try await shrink(.png, [1]).lastPathComponent == "Picture.jpg")
    }

    @Test func rendersTheScreens() async throws {
        let store = FakeMediaKeeper(files: mediaFiles())
        let model = model(store)
        await model.load()
        model.selected = ["n1/IMG_1.HEIC"]
        await model.apply(.smaller)
        model.selected = ["n2/broken.mov"]
        try Screens.render("space-media", width: 660, height: 720) {
            SpaceMediaSheet(model: model, close: {}, confirm: { _ in })
        }
        let storage = SpaceStorageModel(space: "space-1", storage: FakeSpaceStorage(summary: summary()), attachments: nil, media: store)
        await storage.load()
        try Screens.render("space-storage", width: 640, height: 640) {
            KSettingsPane { SpaceStorageSection(model: storage) }
        }
    }
}
