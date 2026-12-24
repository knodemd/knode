import Foundation
import KnodeCore
import Testing
import UIKit
@testable import Knode

/// A download that brings only what the test says.
@MainActor
final class FakeFetcher: ModelFetching {
    var tell: (@MainActor (ModelFetchEvent) -> Void)?
    private(set) var asked: [(pieces: [MeaningPiece], mobileData: Bool)] = []
    private(set) var stops = 0

    func fetch(_ pieces: [MeaningPiece], mobileData: Bool) { asked.append((pieces, mobileData)) }
    func stop() { stops += 1 }
    func finishEvents() async {}
}

@MainActor
@Suite(.serialized)
struct MeaningTests {
    private static let fixture = Bundle(for: FakeFetcher.self).url(forResource: "tiny-test", withExtension: nil, subdirectory: "Fixtures")

    /// Puts a model of a few words where the real one goes.
    private func putModel(in library: SpaceLibrary) throws {
        let fixture = try #require(Self.fixture)
        try FileManager.default.createDirectory(at: library.models, withIntermediateDirectories: true)
        try FileManager.default.copyItem(at: fixture, to: library.models.appending(path: "multilingual-e5-small"))
    }

    private func start(_ test: borrowing TestLibrary, _ fetcher: FakeFetcher = FakeFetcher()) async throws -> AppModel {
        test.library.settings.welcomed = true
        let app = try await AppModel.start(library: test.library, fetcher: fetcher)
        app.meaning.settle = .zero
        app.meaning.isLowPower = { false }
        return app
    }

    private func until(_ what: String, _ condition: () -> Bool) async throws {
        for _ in 0..<3_000 where !condition() { try await Task.sleep(for: .milliseconds(20)) }
        #expect(condition(), "\(what)")
    }

    @Test func isOffUntilThePersonTurnsItOn() async throws {
        let test = try TestLibrary()
        let fetcher = FakeFetcher()
        let app = try await start(test, fetcher)
        #expect(app.meaning.state == .off)
        #expect(app.meaning.size == 487_724_985)
        #expect(fetcher.asked.isEmpty)
        #expect(!FileManager.default.fileExists(atPath: test.library.models.path(percentEncoded: false)))

        app.meaning.turnOn()
        #expect(app.meaning.state == .downloading)
        let first = try #require(fetcher.asked.first)
        #expect(!first.mobileData)
        #expect(first.pieces.reduce(0) { $0 + $1.length } == 487_724_985)
        #expect(try test.library.models.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup == true)

        fetcher.tell?(.waiting(true))
        #expect(app.meaning.state == .waitingForNetwork)
        app.meaning.mobileData = true
        #expect(fetcher.asked.last?.mobileData == true)
    }

    @Test func aDownloadThatStopsGoesOnWithWhatIsMissing() async throws {
        let test = try TestLibrary()
        let fetcher = FakeFetcher()
        let app = try await start(test, fetcher)
        app.meaning.turnOn()
        let pieces = try #require(fetcher.asked.first?.pieces)
        let piece = pieces[0]
        try FileManager.default.createDirectory(at: URL(filePath: piece.path).deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(repeating: 32, count: Int(piece.length)).write(to: URL(filePath: piece.path))
        fetcher.tell?(.arrived(piece: piece.name))
        fetcher.tell?(.progress(piece: pieces[1].name, bytes: 1_000))
        #expect(app.meaning.arrived == Int64(piece.length) + 1_000)

        app.meaning.stopDownload()
        #expect(app.meaning.state == .stopped)
        #expect(app.meaning.arrived == Int64(piece.length))
        // It stays stopped the next time the app starts.
        let again = FakeFetcher()
        let next = try await start(test, again)
        #expect(next.meaning.state == .stopped)
        #expect(again.asked.isEmpty)
        next.meaning.download()
        #expect(again.asked.first?.pieces.count == pieces.count - 1)

        again.tell?(.failed("No server"))
        #expect(next.meaning.state == .failed("No server"))
        await next.meaning.delete()
        #expect(next.meaning.state == .off)
        #expect(next.meaning.arrived == 0)
    }

    @Test func aModelThatIsNotTheExpectedOneIsNeverUsed() async throws {
        let test = try TestLibrary()
        let fetcher = FakeFetcher()
        let app = try await start(test, fetcher)
        app.meaning.turnOn()
        for piece in try #require(fetcher.asked.first?.pieces) {
            let url = URL(filePath: piece.path)
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            // Nothing but holes, so it takes no room.
            FileManager.default.createFile(atPath: piece.path, contents: nil)
            try FileHandle(forWritingTo: url).truncate(atOffset: piece.length)
            fetcher.tell?(.arrived(piece: piece.name))
        }
        #expect(app.meaning.state == .preparing)
        try await until("it is refused") { if case .failed = app.meaning.state { true } else { false } }
        #expect(!app.meaning.isReady)
    }

    @Test func indexesEverySpaceAndFindsByMeaning() async throws {
        let test = try TestLibrary()
        try putModel(in: test.library)
        test.library.settings.meaning = true
        let app = try await start(test)
        let first = app.space
        _ = try await app.store.create(title: "One", body: "the cat sat")
        #expect(await app.createSpace(named: "Other", icon: nil))
        _ = try await app.store.create(title: "Two", body: "a dog ran")
        #expect(app.meaning.state == .on)
        // No word of it is in the note.
        #expect(try await app.store.search("zebra").isEmpty)

        app.changed()
        try await until("both are indexed") {
            app.meaning.indexes[first.id]?.waiting == 0 && app.meaning.indexes[app.space.id].map { $0.notes == 1 && $0.waiting == 0 } == true
        }
        let found = try await app.meaning.search("zebra", in: app.store) { _ in }
        #expect(found.byMeaning)
        #expect(found.hits.map(\.node.title) == ["Two"])

        // A note written later is found by its words, and said to be waiting, until it is indexed.
        app.meaning.isLowPower = { true }
        _ = try await app.store.create(title: "Three", body: "far away")
        app.changed()
        let waiting = try await app.meaning.search("away", in: app.store) { _ in }
        #expect(waiting.waiting == 1)
        #expect(waiting.hits.contains { $0.node.title == "Three" })
        // The pass before may still be ending.
        try await until("it says why") { app.meaning.hold == .lowPower }

        await app.meaning.delete()
        #expect(app.meaning.state == .off)
        #expect(try await app.meaning.search("zebra", in: app.store) { _ in }.hits.isEmpty)
    }

    @Test func leavingTheAppStopsAtOnceAndComingBackGoesOn() async throws {
        let test = try TestLibrary()
        try putModel(in: test.library)
        test.library.settings.meaning = true
        let app = try await start(test)
        for number in 0..<30 {
            _ = try await app.store.create(title: "Note \(number)", body: String(repeating: "the cat sat far away from a dog. ", count: 1_000))
        }
        app.meaning.wake()
        try await until("it is under way") { (app.meaning.indexes[app.space.id]?.waiting ?? 30) < 30 }
        let clock = ContinuousClock()
        let took = await clock.measure { await app.meaning.leave() }
        #expect(took < .seconds(1))
        await test.library.gate.close()
        let left = try #require(app.meaning.indexes[app.space.id]?.waiting)
        #expect(left > 0)
        // Nothing asks for the space while it is closed.
        app.meaning.wake()
        try await Task.sleep(for: .milliseconds(200))
        #expect(app.meaning.indexes[app.space.id]?.waiting == left)

        test.library.gate.open()
        app.meaning.becomeActive()
        try await until("the rest is indexed") { app.meaning.indexes[app.space.id]?.waiting == 0 }
    }

    @Test func indexesInTheBackgroundUntilItIsToldToStop() async throws {
        let test = try TestLibrary()
        try putModel(in: test.library)
        test.library.settings.meaning = true
        let app = try await start(test)
        _ = try await app.store.create(title: "One", body: "the cat sat")
        await app.meaning.leave()
        await app.meaning.indexInBackground()
        #expect(app.meaning.indexes[app.space.id]?.waiting == 0)
        // Over: the next change waits for the app.
        _ = try await app.store.create(title: "Two", body: "a dog ran")
        app.meaning.wake()
        try await Task.sleep(for: .milliseconds(200))
        #expect(app.meaning.indexes[app.space.id]?.notes == 1)
    }

    @Test func aMemoryWarningLetsTheModelGoForAWhile() async throws {
        let test = try TestLibrary()
        try putModel(in: test.library)
        test.library.settings.meaning = true
        let app = try await start(test)
        app.meaning.memoryRest = .milliseconds(300)
        _ = try await app.store.create(title: "One", body: "the cat sat")
        app.changed()
        try await until("it is indexed") { app.meaning.indexes[app.space.id]?.waiting == 0 }
        NotificationCenter.default.post(name: UIApplication.didReceiveMemoryWarningNotification, object: nil)
        try await until("it rests") { app.meaning.hold == .memory }
        let words = try await app.meaning.search("zebra", in: app.store) { _ in }
        #expect(!words.byMeaning)
        try await until("it goes on") { app.meaning.hold == nil }
        #expect(try await app.meaning.search("zebra", in: app.store) { _ in }.byMeaning)
    }
}
