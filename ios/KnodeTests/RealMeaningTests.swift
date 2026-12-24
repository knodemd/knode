import Foundation
import KnodeCore
import Testing
@testable import Knode

/// The real model on 200 invented notes: `TEST_RUNNER_KNODE_MODEL=<folder of the model>`, with the
/// files Knode downloads and its `knode-model.json`.
@MainActor
@Suite(.serialized, .enabled(if: ProcessInfo.processInfo.environment["KNODE_MODEL"] != nil))
struct RealMeaningTests {
    /// Notes in English, and what somebody looks for in Spanish with no word in common.
    private static let targets: [(title: String, body: String, query: String)] = [
        ("Grandma's lentil stew", "Soak overnight, then simmer for two hours with carrots, garlic and smoked paprika.", "receta de legumbres para cenar"),
        ("Car trouble", "The engine makes a grinding noise when braking. The garage can look at it on Thursday.", "avería del coche en el taller"),
        ("Sleep log", "Woke up at 4 again and could not fall back asleep. Less coffee after lunch this week.", "insomnio por la noche"),
        ("Letter to the landlord", "The boiler has been broken for ten days. Asked for a rent reduction until it is repaired.", "queja al dueño del piso por la calefacción"),
        ("Ada's birthday", "She wants a telescope. Surprise party at Grace's place, everybody brings a dessert.", "regalo de cumpleaños para una amiga"),
    ]

    private static let subjects = ["the quarterly budget", "a release checklist", "the garden fence", "a book about bees", "the choir rehearsal", "an expense report", "the bicycle lights",
                                   "a database migration", "the museum visit", "a running plan"]
    private static let remarks = ["Moved to next week because half of the group is away.", "Three open points are left and none is urgent.", "Write down the numbers before the meeting.",
                                  "Ask Grace whether the old version is still in use.", "It took longer than planned, and it was worth it."]

    @Test func aQueryInSpanishFindsANoteInEnglish() async throws {
        let test = try TestLibrary()
        let model = URL(filePath: ProcessInfo.processInfo.environment["KNODE_MODEL"] ?? "")
        try FileManager.default.createDirectory(at: test.library.models, withIntermediateDirectories: true)
        try FileManager.default.copyItem(at: model, to: test.library.models.appending(path: "multilingual-e5-small"))
        test.library.settings.meaning = true
        let app = try await AppModel.start(library: test.library)
        app.meaning.settle = .zero
        app.meaning.isLowPower = { false }
        for number in 0..<(200 - Self.targets.count) {
            let subject = Self.subjects[number % 10]
            let body = (0..<(1 + number % 12)).map { "\(Self.remarks[($0 + number) % 5]) (\(subject), \(number * 7 + $0))" }.joined(separator: "\n\n")
            _ = try await app.store.create(title: "Notes on \(subject) \(number)", body: body)
        }
        for note in Self.targets { _ = try await app.store.create(title: note.title, body: note.body) }

        let clock = ContinuousClock()
        let started = clock.now
        app.meaning.wake()
        while app.meaning.indexes[app.space.id].map({ $0.notes < 200 || $0.waiting > 0 }) ?? true {
            try await Task.sleep(for: .milliseconds(100))
            try #require(started.duration(to: clock.now) < .seconds(900))
        }
        print("MEASURED 200 notes indexed in \(started.duration(to: clock.now))")
        for note in Self.targets {
            #expect(try await app.store.search(note.query).isEmpty)
            var found: MeaningResults?
            let took = try await clock.measure { found = try await app.meaning.search(note.query, in: app.store) { _ in } }
            let place = found?.hits.firstIndex { $0.node.title == note.title }
            print("MEASURED “\(note.query)” finds “\(note.title)” at \(place.map { $0 + 1 } ?? -1) in \(took)")
            #expect(place.map { $0 < 3 } == true, "\(note.query)")
        }
    }
}

/// The system really downloading the model, stopped half way and taken up again, from a server of the
/// person running it that knows `Range`: `TEST_RUNNER_KNODE_MODEL_SERVER=http://localhost:<port>`.
@MainActor
@Suite(.serialized, .enabled(if: ProcessInfo.processInfo.environment["KNODE_MODEL_SERVER"] != nil))
struct RealDownloadTests {
    @Test func downloadsStopsGoesOnAndIsReady() async throws {
        let test = try TestLibrary()
        let app = try await AppModel.start(library: test.library, fetcher: ModelFetcher(server: ProcessInfo.processInfo.environment["KNODE_MODEL_SERVER"]))
        func until(_ condition: () -> Bool) async throws {
            for _ in 0..<1_200 where !condition() {
                if case .failed(let message) = app.meaning.state { Issue.record("\(message)"); return }
                try await Task.sleep(for: .milliseconds(100))
            }
            #expect(condition(), "\(app.meaning.state), \(app.meaning.arrived) of \(app.meaning.size)")
        }
        app.meaning.mobileData = true
        app.meaning.turnOn()
        try await until { app.meaning.arrived > 100_000_000 }
        app.meaning.stopDownload()
        let kept = app.meaning.arrived
        print("MEASURED kept \(kept) of \(app.meaning.size) when stopped")
        #expect(kept > 16_000_000)
        try await Task.sleep(for: .seconds(1))
        #expect(app.meaning.state == .stopped)
        app.meaning.download()
        #expect(app.meaning.arrived == kept)
        try await until { app.meaning.state == .on }
        let files = try FileManager.default.subpathsOfDirectory(atPath: test.library.models.path(percentEncoded: false))
        let size = try files.reduce(0) { try $0 + (test.library.models.appending(path: $1).resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0) }
        print("MEASURED the model takes \(size) bytes here: \(files)")
        #expect(size < 260_000_000)
        await app.meaning.delete()
        #expect(try FileManager.default.contentsOfDirectory(atPath: test.library.models.path(percentEncoded: false)).isEmpty)
    }
}
