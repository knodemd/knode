import CryptoKit
import Foundation
import KnodeCloudMirrorTesting
import Testing

@testable import KnodeCloudMirror

private let space = "01J0000000000000000000SPACE"
private let (mac, phone) = ("01J00000000000000000000MAC", "01J000000000000000000PHONE")

/// A device: the folder its core writes, and the mirror of it. There is no core here: files are
/// written as `FolderTransport` does.
private struct Device {
    let root: URL
    let store: MemoryStore
    let mirror: CloudMirror
    var folder: URL { root.appending(path: "folder") }

    init(_ cloud: MemoryCloud, retryAfter: TimeInterval = 600) {
        root = FileManager.default.temporaryDirectory.appending(path: "mirror-\(UUID().uuidString)")
        store = MemoryStore(cloud)
        mirror = CloudMirror(
            folder: root.appending(path: "folder"), state: root.appending(path: "state"), store: store,
            retryAfter: retryAfter)
    }

    /// The app is closed and opened again.
    func relaunched() -> CloudMirror {
        CloudMirror(folder: folder, state: root.appending(path: "state"), store: store)
    }

    func path(_ rest: String) -> String { "spaces/\(space)/\(rest)" }
    func url(_ rest: String) -> URL { folder.appending(path: path(rest)) }

    func write(_ rest: String, _ text: String) {
        let url = url(rest)
        try! FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try! Data(text.utf8).write(to: url, options: .atomic)
    }

    @discardableResult
    func update(_ device: String, _ number: Int, _ text: String) -> String {
        let name = updateName(device, number, text)
        write(name, text)
        return name
    }

    func snapshot(_ device: String, covers: String, _ text: String = "sealed") {
        write("snapshots/\(device)", "ada\n\(covers)\nmark\n\(text)")
    }

    func read(_ rest: String) -> String? {
        (try? Data(contentsOf: url(rest))).map { String(decoding: $0, as: UTF8.self) }
    }

    func remove(_ rest: String) { try! FileManager.default.removeItem(at: url(rest)) }

    /// The core takes an entry out of the log and keeps it aside.
    func cut(_ number: Int) {
        let from = url(log(number))
        let mark = SHA256.hash(data: try! Data(contentsOf: from)).prefix(8).map { String(format: "%02x", $0) }.joined()
        let aside = url("cut/\(from.lastPathComponent)-\(mark)")
        try! FileManager.default.createDirectory(at: aside.deletingLastPathComponent(), withIntermediateDirectories: true)
        try! FileManager.default.moveItem(at: from, to: aside)
    }

    /// The files of the core, with their content.
    func files() -> [String: String] {
        var out: [String: String] = [:]
        for case let name as String in FileManager.default.enumerator(atPath: folder.path)! {
            if let path = MirrorPath(name) {
                out[path.text] = String(decoding: try! Data(contentsOf: folder.appending(path: name)), as: UTF8.self)
            }
        }
        return out
    }
}

private func updateName(_ device: String, _ number: Int, _ text: String) -> String {
    let hash = SHA256.hash(data: Data(text.utf8)).prefix(8).map { String(format: "%02x", $0) }.joined()
    return "updates/\(device)/" + String(format: "%020d", number) + "-" + hash
}

private func log(_ number: Int) -> String { "log/" + String(format: "%020d", number) }

private func settle(_ devices: Device...) async {
    for _ in 0..<3 { for device in devices { await device.mirror.syncNow() } }
}

private func pair(_ cloud: MemoryCloud) async throws -> (Device, Device) {
    let (one, other) = (Device(cloud), Device(cloud))
    one.write("space.json", "first")
    one.update(mac, 1, "a")
    one.update(mac, 2, "b")
    try await one.mirror.start()
    try await other.mirror.start()
    await settle(one, other)
    #expect(one.files() == other.files())
    #expect(one.files().count == 3)
    return (one, other)
}

@Suite struct MirrorTests {
    @Test func everythingReachesTheOtherDevice() async throws {
        let cloud = MemoryCloud()
        let (one, other) = try await pair(cloud)
        for number in 3...40 { one.update(mac, number, "from the Mac \(number)") }
        for number in 1...40 { other.update(phone, number, "from the phone \(number)") }
        one.write(log(2), "second")
        one.write("keys/2-01J00000000000000000000KEY", "sealed key")
        // What the core has not finished, and what is not its.
        one.write("updates/\(mac)/.01J.tmp", "half")
        one.write("updates/\(mac)/" + String(format: "%020d", 41) + "-0011223344556677", "half")
        one.write("notes.txt", "not of the core")
        await settle(one, other)
        #expect(other.files().count == 83)
        #expect(await cloud.names == Set(other.files().keys))
        guard case .idle(since: .some) = await one.mirror.state else {
            Issue.record("\(await one.mirror.state)")
            return
        }
        // Now it is all there.
        let late = "updates/\(mac)/" + String(format: "%020d", 41) + "-"
        one.write(updateName(mac, 41, "whole"), "wh")
        await settle(one, other)
        #expect(!other.files().keys.contains { $0.contains(late) })
        one.write(updateName(mac, 41, "whole"), "whole")
        await settle(one, other)
        #expect(other.read(updateName(mac, 41, "whole")) == "whole")
        // Nothing new: nothing moves.
        let before = await cloud.changes
        await settle(one, other)
        #expect(await cloud.changes == before)
    }

    @Test func halfFilesAreAskedForAgain() async throws {
        let cloud = MemoryCloud()
        let one = Device(cloud)
        let other = Device(cloud, retryAfter: 0.05)
        one.write("space.json", "first")
        for number in 1...10 { one.update(mac, number, "text \(number)") }
        try await one.mirror.start()
        await settle(one)
        await other.store.setHalves(6)
        try await other.mirror.start()
        await other.mirror.syncNow()
        for (path, text) in other.files() { #expect(await cloud.bytes(path) == Data(text.utf8)) }
        try await Task.sleep(for: .milliseconds(300))
        await other.mirror.syncNow()
        #expect(other.files() == one.files())
    }

    @Test func whatACoreDeletesIsDeletedEverywhere() async throws {
        let cloud = MemoryCloud()
        let (one, other) = try await pair(cloud)
        one.update(mac, 3, "c")
        await settle(one, other)
        // As the core does: the snapshot first, then what it covers but the last one.
        one.snapshot(mac, covers: "\(mac):3")
        one.remove(updateName(mac, 1, "a"))
        one.remove(updateName(mac, 2, "b"))
        await settle(one, other)
        #expect(one.files().count == 3)
        #expect(other.files() == one.files())
        #expect(await cloud.names == Set(one.files().keys))
        // A newer snapshot of the other device takes the place of the first.
        other.snapshot(phone, covers: "\(mac):3,\(phone):1")
        other.remove("snapshots/\(mac)")
        await settle(other, one)
        #expect(one.read("snapshots/\(mac)") == nil)
        #expect(one.read("snapshots/\(phone)") != nil)
    }

    @Test func whatGoesMissingIsNotDeleted() async throws {
        let cloud = MemoryCloud()
        let (one, other) = try await pair(cloud)
        let all = other.files()
        // Someone removes a file, and the log, with no snapshot that covers them.
        one.remove(updateName(mac, 1, "a"))
        one.remove("space.json")
        await settle(one, other)
        #expect(one.files() == all)
        // The last update of a device, which the core never removes.
        one.snapshot(mac, covers: "\(mac):2")
        one.remove(updateName(mac, 2, "b"))
        await settle(one, other)
        #expect(one.read(updateName(mac, 2, "b")) == "b")
        // Someone removes files in the store.
        await cloud.remove(one.path("space.json"))
        await cloud.remove(one.path(updateName(mac, 2, "b")))
        await settle(one, other)
        #expect(await cloud.names == Set(one.files().keys))
        #expect(other.files() == one.files())
        #expect(one.files().count == 4)
    }

    @Test func anEmptyOrMissingFolderComesBack() async throws {
        let cloud = MemoryCloud()
        let (one, other) = try await pair(cloud)
        one.snapshot(mac, covers: "\(mac):2")
        await settle(one, other)
        let all = other.files()
        // While it runs, with everything in it or only the files, and while it does not.
        try FileManager.default.removeItem(at: one.folder)
        try FileManager.default.createDirectory(at: one.folder, withIntermediateDirectories: true)
        await settle(one, other)
        #expect(one.files() == all)
        try FileManager.default.removeItem(at: one.folder.appending(path: "spaces"))
        await settle(one, other)
        #expect(one.files() == all)
        await one.mirror.stop()
        try FileManager.default.removeItem(at: one.folder)
        let again = one.relaunched()
        try await again.start()
        await again.syncNow()
        await settle(other)
        #expect(one.files() == all)
        #expect(await cloud.names == Set(all.keys))
    }

    @Test func aRestartGoesOnWhereItWas() async throws {
        let cloud = MemoryCloud()
        let (one, other) = try await pair(cloud)
        await one.mirror.stop()
        #expect(await one.mirror.state == .off)
        one.update(mac, 3, "written while closed")
        one.snapshot(mac, covers: "\(mac):3")
        one.remove(updateName(mac, 1, "a"))
        other.update(phone, 1, "meanwhile")
        await settle(other)
        let again = one.relaunched()
        try await again.start()
        await again.syncNow()
        await settle(other)
        #expect(one.files() == other.files())
        #expect(one.files().count == 5)
        #expect(one.read(updateName(mac, 1, "a")) == nil)
        #expect(await one.store.fetched.isEmpty)
    }

    @Test func whoSentTheLogFirstKeepsIt() async throws {
        let cloud = MemoryCloud()
        let (one, other) = (Device(cloud), Device(cloud))
        for (device, name) in [(one, mac), (other, phone)] {
            device.write("space.json", "by \(name)")
            device.update(name, 1, "under the key of \(name)")
            try await device.mirror.start()
        }
        await one.mirror.syncNow()
        await other.mirror.syncNow()
        // Nothing of the one that lost went up, and nothing of it is left.
        #expect(other.files() == one.files())
        #expect(await cloud.names == Set(one.files().keys))
        #expect(other.read("space.json") == "by \(mac)")

        // A later entry, with what each did under it, while they could not see each other.
        await one.store.setOffline(true)
        await other.store.setOffline(true)
        for (device, name) in [(one, mac), (other, phone)] {
            device.write("keys/2-01J\(name.suffix(5))", "key of \(name)")
            device.write(log(2), "by \(name)")
            device.write(log(3), "after \(name)")
            device.update(name, 2, "later, by \(name)")
        }
        await one.mirror.syncNow()
        #expect(await one.mirror.state == .offline(waiting: 1))
        await other.store.setOffline(false)
        await other.mirror.syncNow()
        await one.store.setOffline(false)
        await settle(one, other)
        #expect(one.files() == other.files())
        #expect(one.read(log(2)) == "by \(phone)")
        #expect(one.read(log(3)) == "after \(phone)")
        #expect(one.read(updateName(mac, 2, "later, by \(mac)")) == nil)
        #expect(one.read(updateName(mac, 1, "under the key of \(mac)")) != nil)
    }

    @Test func aLogThatArrivesWhileItIsSentIsNoticed() async throws {
        let cloud = MemoryCloud()
        let (one, other) = try await pair(cloud)
        one.write(log(2), "by the Mac")
        other.write(log(2), "by the phone")
        // The other one is faster, after this one looked.
        await one.store.setBeforeSave { [mirror = other.mirror] path in
            if path.hasSuffix("2") { await mirror.syncNow() }
        }
        await settle(one, other)
        #expect(one.read(log(2)) == "by the phone")
        #expect(one.files() == other.files())
    }

    @Test func aSnapshotIsWrittenAgainAndAgain() async throws {
        let cloud = MemoryCloud()
        let (one, other) = try await pair(cloud)
        for round in 1...4 {
            one.snapshot(mac, covers: "\(mac):2", "round \(round)")
            await settle(one, other)
            #expect(other.read("snapshots/\(mac)")?.hasSuffix("round \(round)") == true)
        }
        // Written while the one before is on its way.
        one.snapshot(mac, covers: "\(mac):2", "first")
        await one.store.setBeforeSave { [one] _ in one.snapshot(mac, covers: "\(mac):2", "second") }
        await settle(one, other)
        #expect(other.read("snapshots/\(mac)")?.hasSuffix("second") == true)
    }

    @Test func bigFilesLeaveAndComeBackWhenAskedFor() async throws {
        let cloud = MemoryCloud()
        let (one, other) = try await pair(cloud)
        let blob = "blobs/ab/abcdef"
        one.write(blob, "a big file")
        await settle(one, other)
        #expect(await cloud.bytes(one.path(blob)) == Data("a big file".utf8))
        for device in [one, other] {
            #expect(device.read(blob) == nil)
            #expect(device.read(blob + ".away") == "")
        }
        // Nothing brought it.
        #expect(await other.store.fetched.isEmpty)
        other.write(blob + ".want", "")
        await other.mirror.folderChanged()
        await other.mirror.syncNow()
        #expect(other.read(blob) == "a big file")
        // The core read it.
        other.remove(blob + ".want")
        await other.mirror.syncNow()
        #expect(other.read(blob) == nil)
        #expect(other.read(blob + ".away") == "")
        #expect(await cloud.bytes(one.path(blob)) != nil)
        // The same file, added on both.
        other.write("blobs/cd/cdef", "same")
        one.write("blobs/cd/cdef", "same")
        await settle(one, other)
        #expect(one.read("blobs/cd/cdef") == nil && other.read("blobs/cd/cdef") == nil)
    }

    @Test func noRoomIsSaidAndTriedAgain() async throws {
        let cloud = MemoryCloud()
        let (one, other) = try await pair(cloud)
        await cloud.setRoom(20)
        one.update(mac, 3, "more than what fits in there")
        await one.mirror.syncNow()
        #expect(await one.mirror.state == .quotaFull(waiting: 1))
        await cloud.setRoom(1000)
        await settle(one, other)
        #expect(other.files() == one.files())
    }

    @Test func offlineWaits() async throws {
        let cloud = MemoryCloud()
        let (one, other) = try await pair(cloud)
        await one.store.setOffline(true)
        one.update(mac, 3, "c")
        one.update(mac, 4, "d")
        await one.mirror.syncNow()
        #expect(await one.mirror.state == .offline(waiting: 2))
        await one.store.setOffline(false)
        await settle(one, other)
        #expect(other.files().count == 5)
    }

    @Test func anotherAccountStopsUntilThePersonSays() async throws {
        let (cloud, second) = (MemoryCloud(), MemoryCloud())
        let (one, _) = try await pair(cloud)
        let (all, before) = (one.files(), await cloud.names)
        await one.store.signIn(nil, cloud)
        #expect(await one.mirror.state == .noAccount)
        await one.store.signIn("Grace", second)
        await one.mirror.syncNow()
        #expect(await one.mirror.state == .needsAttention(.otherAccount))
        #expect(await second.names.isEmpty)
        #expect(one.files() == all)
        // Also after the app is closed.
        await one.mirror.stop()
        let again = one.relaunched()
        try await again.start()
        await again.syncNow()
        #expect(await again.state == .needsAttention(.otherAccount))
        // Back to the first one: it goes on.
        await one.store.signIn("Ada", cloud)
        one.update(mac, 3, "c")
        await again.syncNow()
        #expect(await cloud.names == before.union([one.path(updateName(mac, 3, "c"))]))
        await one.store.signIn("Grace", second)
        try await again.startAgain()
        await again.syncNow()
        #expect(await second.names == Set(one.files().keys))
    }

    @Test func whatIsErasedInTheStoreStaysHere() async throws {
        let cloud = MemoryCloud()
        let (one, other) = try await pair(cloud)
        let all = one.files()
        await cloud.erase()
        await settle(one, other)
        #expect(await one.mirror.state == .needsAttention(.erased))
        #expect(one.files() == all && other.files() == all)
        #expect(await cloud.names.isEmpty)
        try await one.mirror.startAgain()
        await one.mirror.syncNow()
        #expect(await cloud.names == Set(all.keys))
    }

    @Test func startingAgainAsksForTheBigFilesThatWereAway() async throws {
        let cloud = MemoryCloud()
        let (one, other) = try await pair(cloud)
        let blob = "blobs/ab/abcdef"
        one.write(blob, "a big file")
        await settle(one, other)
        #expect(one.read(blob + ".away") == "")
        let mark = try Data(contentsOf: one.folder.appending(path: ".mirror"))
        await cloud.erase()
        await settle(one, other)
        try await one.mirror.startAgain()
        // Without them, and with another mark, the core writes the file again.
        #expect(one.read(blob + ".away") == nil)
        #expect(try Data(contentsOf: one.folder.appending(path: ".mirror")) != mark)
        one.write(blob, "a big file")
        await one.mirror.syncNow()
        #expect(await cloud.bytes(one.path(blob)) == Data("a big file".utf8))
    }

    @Test func pathsThatLeaveTheFolderAreNotTaken() async throws {
        let cloud = MemoryCloud()
        let (one, _) = try await pair(cloud)
        for path in ["../out", "spaces/../../out", "spaces/a/log/../../../../out", ".mirror", "spaces/a/keys/1-../x"] {
            #expect(MirrorPath(path) == nil)
            let file = one.root.appending(path: UUID().uuidString)
            try Data("x".utf8).write(to: file)
            await one.mirror.handle(.arrived([RemoteFile(path: path, content: file, tag: nil)]))
        }
        #expect(one.files().count == 3)
    }

    @Test func threeDevicesThatComeAndGoEndTheSame() async throws {
        for _ in 0..<8 {
            let cloud = MemoryCloud()
            let names = [mac, phone, "01J000000000000000000TABLET"]
            let devices = names.map { _ in Device(cloud, retryAfter: 0.01) }
            devices[0].write("space.json", "first")
            for device in devices { try await device.mirror.start() }
            await devices[0].mirror.syncNow()
            var numbers = [0, 0, 0]
            for _ in 0..<60 {
                let one = Int.random(in: 0..<3)
                let device = devices[one]
                switch Int.random(in: 0..<6) {
                case 0...2:
                    numbers[one] += 1
                    device.update(names[one], numbers[one], "\(one) \(numbers[one])")
                case 3:
                    await device.store.setOffline(Bool.random())
                case 4:
                    await device.store.setHalves(2)
                    await device.mirror.syncNow()
                default:
                    await device.mirror.syncNow()
                }
            }
            for device in devices {
                await device.store.setOffline(false)
                await device.store.setHalves(0)
            }
            for _ in 0..<6 {
                for device in devices { await device.mirror.syncNow() }
                try await Task.sleep(for: .milliseconds(20))
            }
            let written = 1 + numbers.reduce(0, +)
            #expect(devices[0].files().count == written)
            #expect(devices[0].files() == devices[1].files())
            #expect(devices[1].files() == devices[2].files())
        }
    }

    @Test func aMirrorThatLostItsJournalAsksBeforeAnotherAccount() async throws {
        let (ada, bob) = (MemoryCloud(), MemoryCloud())
        let one = Device(ada)
        one.write("space.json", "first")
        one.update(mac, 1, "a")
        try await one.mirror.start()
        await settle(one)
        await one.mirror.stop()
        try FileManager.default.removeItem(at: one.root.appending(path: "state"))
        await one.store.signIn("Bob", bob)
        let again = one.relaunched()
        try await again.start()
        await again.syncNow()
        #expect(await bob.names.isEmpty)
    }

    @Test func startingAgainWithNoNetworkIsNotForAnotherAccount() async throws {
        let (ada, bob) = (MemoryCloud(), MemoryCloud())
        let (one, _) = try await pair(ada)
        await ada.erase()
        await one.mirror.syncNow()
        // Nobody can say who is signed in while this runs.
        let deaf = DeafStore()
        let mirror = CloudMirror(folder: one.folder, state: one.root.appending(path: "state"), store: deaf)
        await one.mirror.stop()
        try await mirror.start()
        try await mirror.startAgain()
        await mirror.stop()
        await one.store.signIn("Bob", bob)
        let again = one.relaunched()
        try await again.start()
        await again.syncNow()
        #expect(await bob.names.isEmpty)
    }

    @Test func whatWaitedInAFolderThatWasEmptiedIsForTheCore() async throws {
        let cloud = MemoryCloud()
        let (one, other) = try await pair(cloud)
        await one.store.setOffline(true)
        let late = one.update(mac, 3, "written with no network")
        await one.mirror.syncNow()
        try FileManager.default.removeItem(at: one.folder)
        await one.store.setOffline(false)
        await settle(one, other)
        // Only the core can bring it back.
        #expect(one.read(late) == nil)
        #expect(one.files().count == 3)
    }

    /// The account of the mark is enough to go on, and another one asks.
    @Test func aMirrorThatLostItsJournalGoesOnWithItsOwnAccount() async throws {
        let cloud = MemoryCloud()
        let (one, _) = try await pair(cloud)
        await one.mirror.stop()
        try FileManager.default.removeItem(at: one.root.appending(path: "state"))
        let again = one.relaunched()
        try await again.start()
        one.update(mac, 3, "c")
        await again.syncNow()
        #expect(await cloud.names == Set(one.files().keys))
        #expect(await cloud.names.count == 4)
    }

    /// A mark of before it had the account, or written with no network.
    @Test func aMarkWithNoAccountAndNoJournalAsks() async throws {
        let cloud = MemoryCloud()
        let one = Device(cloud)
        one.write("space.json", "first")
        try Data("an old mark".utf8).write(to: one.folder.appending(path: ".mirror"))
        try await one.mirror.start()
        await one.mirror.syncNow()
        #expect(await one.mirror.state == .needsAttention(.otherAccount))
        #expect(await cloud.names.isEmpty)
        try await one.mirror.startAgain()
        await one.mirror.syncNow()
        #expect(await cloud.names == Set(one.files().keys))
    }

    /// Accepted with no network, after everything was erased: it goes on with the same account.
    @Test func startingAgainWithNoNetworkGoesOnWhenItIsBack() async throws {
        let cloud = MemoryCloud()
        let (one, _) = try await pair(cloud)
        await cloud.erase()
        await one.mirror.syncNow()
        await one.mirror.stop()
        let deaf = CloudMirror(folder: one.folder, state: one.root.appending(path: "state"), store: DeafStore())
        try await deaf.startAgain()
        #expect(await deaf.state == .needsAttention(.erased))
        await deaf.stop()
        let again = one.relaunched()
        try await again.start()
        await again.syncNow()
        #expect(await cloud.names == Set(one.files().keys))
    }

    @Test func theEndOfALogTheCoreCutsGoesFromTheStore() async throws {
        let cloud = MemoryCloud()
        let (one, other) = try await pair(cloud)
        one.write(log(2), "second")
        one.write(log(3), "of a branch that lost")
        await settle(one, other)
        #expect(await cloud.names.contains(one.path(log(3))))
        one.cut(3)
        await settle(one, other)
        #expect(await !cloud.names.contains(one.path(log(3))))
        #expect(one.read(log(3)) == nil && other.read(log(3)) == nil)
        #expect(one.read(log(2)) == "second")
    }

    /// The winner's entry 3 comes before its 2 (its asset failed). Something takes it out
    /// of the folder of the loser, and the winner is not there any more.
    @Test func anEntryOfTheWinnerIsNotDeletedFromTheStore() async throws {
        let cloud = MemoryCloud()
        let (one, other) = try await pair(cloud)
        await other.store.setOffline(true)
        other.write(log(2), "by the phone")
        await other.mirror.folderChanged()
        one.write(log(2), "by the Mac")
        one.write(log(3), "after the Mac")
        await one.mirror.syncNow()
        await one.mirror.stop()
        let temporary = one.root.appending(path: "copy")
        try FileManager.default.copyItem(at: one.url(log(3)), to: temporary)
        await other.mirror.handle(.arrived([
            RemoteFile(path: other.path(log(2)), content: nil, tag: nil),
            RemoteFile(path: other.path(log(3)), content: temporary, tag: nil),
        ]))
        #expect(other.read(log(3)) == "after the Mac")
        other.remove(log(3))
        await other.mirror.folderChanged()
        await other.store.setOffline(false)
        await other.mirror.syncNow()
        #expect(await cloud.names.contains(one.path(log(3))), "gone from iCloud")
    }

    /// The folder is put back from a copy of before, mark included.
    @Test func anOldCopyOfTheFolderDeletesNothingFromTheStore() async throws {
        let cloud = MemoryCloud()
        let (one, other) = try await pair(cloud)
        let copy = other.root.appending(path: "backup")
        try FileManager.default.copyItem(at: other.folder, to: copy)
        one.write(log(2), "second")
        await settle(one, other)
        #expect(other.read(log(2)) == "second")
        await one.mirror.stop()
        await other.mirror.stop()
        try FileManager.default.removeItem(at: other.folder)
        try FileManager.default.copyItem(at: copy, to: other.folder)
        let again = other.relaunched()
        try await again.start()
        await again.syncNow()
        await again.syncNow()
        #expect(await cloud.names.contains(one.path(log(2))), "gone from iCloud")
        #expect(other.read(log(2)) == "second")
    }

    /// Erased on purpose, then another account and back.
    @Test func erasedStaysErasedAfterAnotherAccount() async throws {
        let (cloud, second) = (MemoryCloud(), MemoryCloud())
        let (one, _) = try await pair(cloud)
        await cloud.erase()
        await one.mirror.syncNow()
        #expect(await one.mirror.state == .needsAttention(.erased))
        await one.store.signIn("Grace", second)
        await one.store.signIn("Ada", cloud)
        await one.mirror.syncNow()
        #expect(await cloud.names.isEmpty, "went up again without asking")
        #expect(await one.mirror.state == .needsAttention(.erased))
        // The answer about the other account is not one about what was erased.
        await one.store.signIn("Grace", second)
        await one.mirror.syncNow()
        #expect(await one.mirror.state == .needsAttention(.otherAccount))
        try await one.mirror.startAgain()
        await one.mirror.syncNow()
        #expect(await one.mirror.state == .needsAttention(.erased))
        #expect(await second.names.isEmpty)
        try await one.mirror.startAgain()
        await one.mirror.syncNow()
        #expect(await second.names == Set(one.files().keys))
    }
}

private actor DeafStore: RemoteStore {
    func start(_ mirror: any RemoteStoreDelegate, fresh: Bool) async throws {}
    func stop() async {}
    func send(saves: [String], deletes: [String]) async {}
    func fetch(_ path: String) async throws -> URL? { throw RemoteFailure.later(nil) }
    func syncNow() async {}
}
