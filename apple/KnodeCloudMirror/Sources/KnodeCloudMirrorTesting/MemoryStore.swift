import Foundation
import KnodeCloudMirror

/// What several `MemoryStore`s share: iCloud, as far as the mirror can tell, without iCloud.
public actor MemoryCloud {
    struct Kept: Sendable {
        var bytes: Data
        var version: Int
    }

    private(set) var files: [String: Kept] = [:]
    public private(set) var changes: [String: Int] = [:]
    private var last = 0
    private(set) var erasures = 0
    /// How many bytes fit.
    public var room = Int.max

    public init() {}

    public func setRoom(_ bytes: Int) { room = bytes }
    public var names: Set<String> { Set(files.keys) }
    public func bytes(_ path: String) -> Data? { files[path]?.bytes }

    /// As someone does in Settings.
    public func erase() {
        files = [:]
        changes = [:]
        erasures += 1
    }

    /// As someone who removes one file in some other way.
    public func remove(_ path: String) {
        last += 1
        files[path] = nil
        changes[path] = last
    }

    enum Answer { case saved(Int), taken(Kept), gone, full }

    func save(_ path: String, _ bytes: Data, over version: Int?) -> Answer {
        if let kept = files[path], kept.version != version { return .taken(kept) }
        if files[path] == nil, version != nil { return .gone }
        guard files.values.reduce(bytes.count, { $0 + $1.bytes.count }) <= room else { return .full }
        last += 1
        files[path] = Kept(bytes: bytes, version: last)
        changes[path] = last
        return .saved(last)
    }

    func since(_ point: Int) -> (changed: [String: Kept?], point: Int) {
        let paths = changes.filter { $0.value > point }.keys
        return (Dictionary(uniqueKeysWithValues: paths.map { ($0, files[$0]) }), last)
    }
}

/// One device's way to a `MemoryCloud`, which can go wrong in the ways iCloud does.
public actor MemoryStore: RemoteStore {
    private var cloud: MemoryCloud
    private var account: String
    private var mirror: (any RemoteStoreDelegate)?
    private var point = 0
    private var erasures: Int?
    private var saves: [String] = []
    private var deletes: [String] = []

    /// No network.
    public var isOffline = false
    /// Files that arrive cut in half this many times.
    public var halves = 0
    /// How many files come and go at a time, in any order.
    public var batch = 7
    /// Called before each file is sent, to change something meanwhile.
    public var beforeSave: (@Sendable (String) async -> Void)?
    public private(set) var fetched: [String] = []

    public init(_ cloud: MemoryCloud, account: String = "Ada") {
        self.cloud = cloud
        self.account = account
    }

    public func setOffline(_ offline: Bool) async {
        isOffline = offline
        await mirror?.handle(.condition(offline ? .offline : .working))
    }

    public func setHalves(_ count: Int) { halves = count }
    public func setBeforeSave(_ call: (@Sendable (String) async -> Void)?) { beforeSave = call }

    /// The person signs in with another account, which has its own files, or out.
    public func signIn(_ name: String?, _ other: MemoryCloud) async {
        (saves, deletes, point, erasures) = ([], [], 0, nil)
        cloud = other
        guard let name else {
            isOffline = true
            return await mirror?.handle(.condition(.noAccount)) ?? ()
        }
        isOffline = false
        account = name
        await mirror?.handle(.account(name))
    }

    public func start(_ mirror: any RemoteStoreDelegate, fresh: Bool) async throws {
        self.mirror = mirror
        if fresh { (saves, deletes, point, erasures) = ([], [], 0, nil) }
        await mirror.handle(.account(account))
    }

    public func stop() async { mirror = nil }

    public func send(saves: [String], deletes: [String]) async {
        self.saves += saves.filter { !self.saves.contains($0) }
        self.deletes += deletes.filter { !self.deletes.contains($0) }
    }

    public func fetch(_ path: String) async throws -> URL? {
        guard !isOffline else { throw RemoteFailure.later(nil) }
        fetched.append(path)
        return try await cloud.bytes(path).map(file)
    }

    public func syncNow() async {
        guard !isOffline, mirror != nil else { return }
        await receive()
        while !isOffline, mirror != nil, !saves.isEmpty || !deletes.isEmpty { await push() }
    }

    private func receive() async {
        let now = await cloud.erasures
        if let erasures, erasures != now {
            self.erasures = now
            return await mirror?.handle(.erased) ?? ()
        }
        erasures = now
        let (changed, point) = await cloud.since(point)
        var files: [RemoteFile] = []
        for (path, kept) in changed.shuffled() {
            guard let kept else { continue }
            let isBig = path.contains("/blobs/")
            var bytes = kept.bytes
            if halves > 0, path.contains("/updates/") {
                halves -= 1
                bytes = bytes.prefix(bytes.count / 2)
            }
            let tag = Data("\(kept.version)".utf8)
            files.append(RemoteFile(path: path, content: isBig ? nil : try? file(bytes), tag: tag))
        }
        for start in stride(from: 0, to: files.count, by: batch) {
            await mirror?.handle(.arrived(Array(files[start..<min(start + batch, files.count)])))
        }
        await mirror?.handle(.removed(changed.filter { $0.value == nil }.map(\.key)))
        self.point = point
        await mirror?.handle(.caughtUp)
    }

    private func push() async {
        let (sending, deleting) = (saves.shuffled().prefix(batch), deletes)
        saves.removeAll { sending.contains($0) }
        deletes = []
        var saved: [(path: String, tag: Data?)] = []
        for path in sending {
            await beforeSave?(path)
            guard let out = await mirror?.outgoing(path), let bytes = try? Data(contentsOf: out.content) else { continue }
            let version = out.tag.flatMap { Int(String(decoding: $0, as: UTF8.self)) }
            switch await cloud.save(path, bytes, over: version) {
            case .saved(let version):
                saved.append((path, Data("\(version)".utf8)))
            case .taken(let kept):
                // What the store has of a big file is the same: its name says what it is.
                if path.contains("/blobs/") {
                    saved.append((path, nil))
                } else if let content = try? file(kept.bytes) {
                    let tag = Data("\(kept.version)".utf8)
                    await mirror?.handle(.taken(RemoteFile(path: path, content: content, tag: tag)))
                }
            case .gone:
                await mirror?.handle(.failed(path, .gone))
            case .full:
                await mirror?.handle(.failed(path, .quota))
            }
        }
        for path in deleting { await cloud.remove(path) }
        if !saved.isEmpty { await mirror?.handle(.saved(saved)) }
        if !deleting.isEmpty { await mirror?.handle(.deleted(deleting)) }
    }

    private func file(_ bytes: Data) throws -> URL {
        let url = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try bytes.write(to: url)
        return url
    }
}
