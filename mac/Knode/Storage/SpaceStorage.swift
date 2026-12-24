import Foundation
import KnodeCore

/// How much room a space takes, what fills it and its limits (`PROTOCOL.md`, "Storage"). Every size
/// is computed by the core on this Mac; the app only shows it.
///
/// `ServiceSpaceStore` implements it through Knode Service, `CoreSpaceStore` with the core in the
/// app, and `RoutingSpaceStore` with whichever of the two holds the space.
protocol SpaceStorage: Sendable {
    /// What the space takes, with its `top` largest files.
    func storageSummary(top: Int, in space: Space.ID) async throws -> StorageSummary
    /// What the space would take after adding `size` bytes, and whether to ask first.
    func storageCheck(adding size: Int64, in space: Space.ID) async throws -> StorageCheck
    /// Changes the soft limit (`0` never warns); `nil` leaves it as it is.
    func setStorageLimits(warnAt: Int64?, in space: Space.ID) async throws -> StorageLimits
}

/// The bytes a space takes, by kind.
struct StorageKinds: Hashable, Sendable, Decodable {
    var notes: Int64
    var photos: Int64
    var videos: Int64
    var audio: Int64
    var other: Int64
    /// Files only deleted nodes use: a purge frees them.
    var deleted: Int64
}

/// What one source, agent or person added.
struct StorageSource: Hashable, Sendable, Decodable {
    var actor: String
    var kind: String
    var size: Int64
    var files: Int
}

/// One of the largest files of a space.
struct StorageFile: Hashable, Sendable, Decodable, Identifiable {
    var node: Node.ID
    var title: String
    var kind: String
    var name: String
    var size: Int64
    var mediaType: String
    var addedBy: String

    var id: String { "\(node)/\(name)" }
}

/// The limits of a space.
struct StorageLimits: Hashable, Sendable, Decodable {
    /// The largest file a space attaches: 100 MB. A video larger than that keeps only its audio.
    var maxFile: Int64
    /// The soft limit; `0` never warns.
    var warnAt: Int64
}

/// How much room a space takes: `storage.summary`.
struct StorageSummary: Hashable, Sendable, Decodable {
    var total: Int64
    var kinds: StorageKinds
    var nodes: Int
    var files: Int
    var photos: Int
    var recordings: Int
    var sources: [StorageSource]
    var largest: [StorageFile]
    var limits: StorageLimits
    var over: Bool
}

/// What a space would take after adding some bytes: `storage.check`.
struct StorageCheck: Hashable, Sendable, Decodable {
    var total: Int64
    var after: Int64
    var warnAt: Int64
    var warn: Bool
    /// What the server of the space last said, and whether the bytes would not fit there.
    var cloud: CloudStorage?
    var pastCloud: Bool?
}

/// How much a space takes on its server, and the limit that stops this person first:
/// `storage.cloud`.
struct CloudStorage: Hashable, Sendable, Decodable {
    var server: String
    /// Everything in the space there, encrypted.
    var space: Int64
    /// What this person sent of it.
    var yours: Int64
    /// Whether the space counts for this person's account, as it does for whoever made it.
    var countsForYou: Bool
    /// What counts against the limit.
    var used: Int64
    /// `nil` when the server has no limit.
    var limit: Int64?
    var almostFull: Bool

    var left: Int64 { max(0, (limit ?? .max) - used) }
}

enum StorageText {
    /// A size for people, such as `1.2 GB`.
    static func size(_ bytes: Int64) -> String {
        ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)
    }

    /// Who added files, for people: a source id becomes its name.
    static func actor(_ actor: String) -> String {
        switch actor {
        case "photos-library": String(localized: "Photos library")
        case "voice-memos": String(localized: "Voice Memos")
        case "recorder": String(localized: "Meetings")
        case "photos": String(localized: "Photos")
        default: actor
        }
    }
}

// MARK: - Knode Service

extension ServiceSpaceStore: SpaceStorage {
    func storageSummary(top: Int, in space: Space.ID) async throws -> StorageSummary {
        let path = try path(space)
        return try await call("storage.summary", ["space": .string(path), "top": .int(Int64(top))], as: StorageSummary.self)
    }

    func storageCheck(adding size: Int64, in space: Space.ID) async throws -> StorageCheck {
        let path = try path(space)
        return try await call("storage.check", ["space": .string(path), "size": .int(max(size, 0))], as: StorageCheck.self)
    }

    func setStorageLimits(warnAt: Int64?, in space: Space.ID) async throws -> StorageLimits {
        let path = try path(space)
        var params: [String: JSONValue] = ["space": .string(path), "by": author]
        if let warnAt { params["warn_at"] = .int(max(warnAt, 0)) }
        return try await call("storage.configure", params, as: StorageLimits.self)
    }
}

// MARK: - The core in the app

extension CoreSpaceStore: SpaceStorage {
    func storageSummary(top: Int, in space: Space.ID) async throws -> StorageSummary {
        let core = try self.core(space)
        let s = try await run { try core.storageSummary(top: UInt32(clamping: max(top, 0))) }
        return StorageSummary(
            total: Int64(clamping: s.total),
            kinds: StorageKinds(
                notes: Int64(clamping: s.kinds.notes), photos: Int64(clamping: s.kinds.photos),
                videos: Int64(clamping: s.kinds.videos), audio: Int64(clamping: s.kinds.audio),
                other: Int64(clamping: s.kinds.other), deleted: Int64(clamping: s.kinds.deleted)
            ),
            nodes: Int(clamping: s.nodes), files: Int(clamping: s.files),
            photos: Int(clamping: s.photos), recordings: Int(clamping: s.recordings),
            sources: s.sources.map { StorageSource(actor: $0.actor, kind: $0.kind, size: Int64(clamping: $0.size), files: Int(clamping: $0.files)) },
            largest: s.largest.map {
                StorageFile(node: $0.node, title: $0.title, kind: $0.kind, name: $0.name, size: Int64(clamping: $0.size),
                            mediaType: $0.mediaType, addedBy: $0.addedBy)
            },
            limits: StorageLimits(s.limits), over: s.over
        )
    }

    func storageCheck(adding size: Int64, in space: Space.ID) async throws -> StorageCheck {
        let core = try self.core(space)
        let c = try await run { try core.storageCheck(size: UInt64(max(size, 0))) }
        return StorageCheck(total: Int64(clamping: c.total), after: Int64(clamping: c.after), warnAt: Int64(clamping: c.warnAt), warn: c.warn)
    }

    func setStorageLimits(warnAt: Int64?, in space: Space.ID) async throws -> StorageLimits {
        let core = try self.core(space)
        let author = author
        let warn = warnAt.map { UInt64(max($0, 0)) }
        return StorageLimits(try await run { try core.setStorageLimits(warnAt: warn, by: author) })
    }
}

extension StorageLimits {
    init(_ l: KnodeCore.StorageLimits) {
        self.init(maxFile: Int64(clamping: l.maxFile), warnAt: Int64(clamping: l.warnAt))
    }
}

// MARK: - Whichever holds the space

extension RoutingSpaceStore: SpaceStorage {
    func storageSummary(top: Int, in space: Space.ID) async throws -> StorageSummary {
        try await storage(space) { try await $0.storageSummary(top: top, in: space) }
    }

    func storageCheck(adding size: Int64, in space: Space.ID) async throws -> StorageCheck {
        try await storage(space) { try await $0.storageCheck(adding: size, in: space) }
    }

    func setStorageLimits(warnAt: Int64?, in space: Space.ID) async throws -> StorageLimits {
        try await storage(space) { try await $0.setStorageLimits(warnAt: warnAt, in: space) }
    }

    private func storage<T: Sendable>(_ space: Space.ID, _ work: (any SpaceStorage) async throws -> T) async throws -> T {
        try await route(space) { store in
            guard let store = store as? any SpaceStorage else {
                throw SpaceStoreError.unsupported(String(localized: "this space cannot say how much room it takes"))
            }
            return try await work(store)
        }
    }
}
