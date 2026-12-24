import Foundation
import KnodeCloudMirror
import KnodeCloudMirrorTesting
import KnodeCore
import Testing

/// Two devices of one person, each with the real core and a folder of its own, that only share a
/// store in memory in the place of iCloud. Nothing here reaches iCloud.
private final class Device: Sendable {
    static let by = Provenance(kind: .person, actor: "Ada", session: nil, source: nil)
    let root: URL
    let store: MemoryStore
    let mirror: CloudMirror
    let sync: KnodeSync

    init(_ cloud: MemoryCloud, phrase: String) async throws {
        root = FileManager.default.temporaryDirectory.appending(path: "Cloud-\(UUID().uuidString)")
        for name in ["folder", "notes"] {
            try FileManager.default.createDirectory(at: root.appending(path: name), withIntermediateDirectories: true)
        }
        store = MemoryStore(cloud)
        mirror = CloudMirror(folder: root.appending(path: "folder"), state: root.appending(path: "state"), store: store)
        sync = try KnodeSync.throughFolder(
            phrase: phrase, notes: root.appending(path: "notes").path, folder: root.appending(path: "folder").path)
        try await mirror.start()
    }

    func path(_ name: String) -> String { root.appending(path: "\(name).knode").path }

    /// What the app does when it comes to the front.
    @discardableResult
    func round(_ space: KnodeSpace) async throws -> SyncReport {
        await mirror.syncNow()
        let report = try sync.sync(space: space)
        await mirror.syncNow()
        return report
    }

    deinit { try? FileManager.default.removeItem(at: root) }
}

struct CloudMirrorTests {
    private func settle(_ one: Device, _ here: KnodeSpace, _ other: Device, _ there: KnodeSpace) async throws {
        for _ in 0..<3 {
            try await one.round(here)
            try await other.round(there)
        }
        for report in [try await one.round(here), try await other.round(there)] {
            #expect(report.refused.isEmpty)
            #expect(report.waiting == 0 && report.missing == 0)
        }
    }

    @Test func twoDevicesShareASpace() async throws {
        let (cloud, phrase, by) = (MemoryCloud(), newRecoveryPhrase(), Device.by)
        let mac = try await Device(cloud, phrase: phrase)
        let phone = try await Device(cloud, phrase: phrase)
        let here = try KnodeSpace.create(path: mac.path("Garden"), name: "Garden")
        let plan = try here.createNode(title: "Plan", body: "One. Two.", by: by)
        let old = try here.createNode(title: "Old", body: "goes away", by: by)
        try mac.sync.add(space: here)
        try await mac.round(here)

        // The other device knows only the phrase.
        await phone.mirror.syncNow()
        let found = try #require(try phone.sync.spaces().first)
        #expect(found.name == "Garden")
        let there = try phone.sync.bring(id: found.id, path: phone.path("Garden"))
        try await settle(mac, here, phone, there)
        #expect(try there.getNode(id: plan.id)?.body == "One. Two.")

        // Both write at once, with no network on one of them, and one deletes.
        await phone.store.setOffline(true)
        _ = try here.updateNode(id: plan.id, title: nil, body: "One, on the Mac. Two.", by: by)
        _ = try there.updateNode(id: plan.id, title: nil, body: "One. Two, on the phone.", by: by)
        let new = try there.createNode(title: "From the phone", body: "x", by: by)
        try there.deleteNode(id: old.id, by: by)
        try await phone.round(there)
        guard case .offline(let waiting) = await phone.mirror.state, waiting > 0 else {
            Issue.record("\(await phone.mirror.state)")
            return
        }
        try await mac.round(here)
        await phone.store.setOffline(false)
        try await settle(mac, here, phone, there)
        for space in [here, there] {
            #expect(try space.getNode(id: plan.id)?.body == "One, on the Mac. Two, on the phone.")
            #expect(try space.getNode(id: new.id)?.title == "From the phone")
            #expect(try space.getNode(id: old.id) == nil)
        }
    }

    @Test func anAttachmentComesWhenItIsAskedFor() async throws {
        let (cloud, phrase, by) = (MemoryCloud(), newRecoveryPhrase(), Device.by)
        let mac = try await Device(cloud, phrase: phrase)
        let phone = try await Device(cloud, phrase: phrase)
        let here = try KnodeSpace.create(path: mac.path("Garden"), name: "Garden")
        let note = try here.createNode(title: "Map", body: "", by: by)
        let file = mac.root.appending(path: "map.txt")
        let bytes = Data((0..<300_000).map { UInt8(truncatingIfNeeded: $0 &* 31) })
        try bytes.write(to: file)
        let hash = try here.attachFile(node: note.id, path: file.path, by: by).hash
        try mac.sync.add(space: here)
        try await mac.round(here)
        await phone.mirror.syncNow()
        let there = try phone.sync.bring(id: here.info().id, path: phone.path("Garden"))
        try await settle(mac, here, phone, there)

        #expect(try phone.sync.missingFiles(space: there) == [hash])
        #expect(blobs(mac).isEmpty && blobs(phone).isEmpty)
        #expect(try phone.sync.fetchFile(space: there, hash: hash) == false)
        await phone.mirror.folderChanged()
        await phone.mirror.syncNow()
        #expect(try phone.sync.fetchFile(space: there, hash: hash))
        #expect(try phone.sync.missingFiles(space: there).isEmpty)
        // Once it is in the space, it leaves the folder.
        await phone.mirror.syncNow()
        #expect(blobs(phone).isEmpty)
    }

    @Test func aSpaceAddedOnBothBeforeTheyMetEndsAsOne() async throws {
        let (cloud, phrase, by) = (MemoryCloud(), newRecoveryPhrase(), Device.by)
        let mac = try await Device(cloud, phrase: phrase)
        let phone = try await Device(cloud, phrase: phrase)
        do {
            let space = try KnodeSpace.create(path: mac.path("Garden"), name: "Garden")
            _ = try space.createNode(title: "Same", body: "text", by: by)
        }
        try FileManager.default.copyItem(atPath: mac.path("Garden"), toPath: phone.path("Garden"))
        let here = try KnodeSpace.open(path: mac.path("Garden"))
        let there = try KnodeSpace.open(path: phone.path("Garden"))
        let one = try here.createNode(title: "Mac", body: "a", by: by)
        let other = try there.createNode(title: "Phone", body: "b", by: by)
        // Neither has seen what the other sent.
        for (device, space) in [(mac, here), (phone, there)] {
            try device.sync.add(space: space)
            _ = try device.sync.sync(space: space)
        }
        try await settle(mac, here, phone, there)
        for space in [here, there] {
            #expect(try space.getNode(id: one.id)?.body == "a")
            #expect(try space.getNode(id: other.id)?.body == "b")
            #expect(try space.recent(limit: 10).count == 3)
        }
    }

    @Test func thePhraseIsKeptAndNeverReplaced() throws {
        let keychain = PhraseKeychain(service: "knode-tests-\(UUID().uuidString)")
        #expect(try keychain.phrase() == nil)
        try keychain.save("one two three")
        try keychain.save("one two three")
        #expect(try keychain.phrase() == "one two three")
        #expect(throws: PhraseKeychain.Failure.another) { try keychain.save("four five six") }
        try keychain.remove()
        try keychain.remove()
        #expect(try keychain.phrase() == nil)
    }

    /// The big files in the folder of a device.
    private func blobs(_ device: Device) -> [String] {
        let all = FileManager.default.enumerator(atPath: device.root.appending(path: "folder/spaces").path)
        return (all?.compactMap { $0 as? String } ?? []).filter {
            $0.contains("/blobs/") && ($0 as NSString).pathExtension.isEmpty && ($0 as NSString).lastPathComponent.count > 2
        }
    }
}
