import Foundation
import Testing
@testable import KnodeWatch

@MainActor
struct OutboxTests {
    let folder = URL.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
    let defaults = UserDefaults(suiteName: UUID().uuidString)!

    private func outbox() -> WatchOutbox { WatchOutbox(folder: folder, defaults: defaults) }

    private func record(_ outbox: WatchOutbox, _ kind: WatchLink.Kind = .voiceNote) throws -> WatchLink.Recording {
        let recording = outbox.draft(kind)
        try Data("sound".utf8).write(to: outbox.prepare(recording))
        return recording
    }

    @Test func aRecordingStaysUntilTheIPhoneHasIt() throws {
        let outbox = outbox()
        let recording = try record(outbox)
        #expect(outbox.waiting.isEmpty)
        outbox.send(recording.id)
        #expect(outbox.waiting.map(\.recording) == [recording])
        #expect(self.outbox().waiting.count == 1)
        outbox.received(UUID())
        #expect(outbox.waiting.count == 1)
        outbox.received(recording.id)
        #expect(outbox.waiting.isEmpty)
        #expect(outbox.delivered == [recording])
        #expect(try FileManager.default.contentsOfDirectory(atPath: folder.path(percentEncoded: false)).isEmpty)
        #expect(self.outbox().delivered == [recording])
    }

    @Test func whatAFlatBatteryCutShortIsSentToo() throws {
        let first = outbox()
        let recording = try record(first)
        // Nothing was said when this one ended.
        let empty = first.draft(.meeting)
        try Data().write(to: first.prepare(empty))
        #expect(outbox().waiting.map(\.id) == [recording.id])
    }

    @Test func aDiscardedOneLeavesNothing() throws {
        let outbox = outbox()
        let recording = try record(outbox)
        outbox.discard(recording.id)
        #expect(outbox.waiting.isEmpty)
        #expect(try FileManager.default.contentsOfDirectory(atPath: folder.path(percentEncoded: false)).isEmpty)
    }

    @Test func itGoesToTheProjectChosenWhileThereIsOne() {
        let outbox = outbox()
        #expect(outbox.draft(.meeting).space == nil)
        outbox.use(.init(space: "s", spaceName: "Work", projects: [.init(id: "p", title: "Oats")]))
        outbox.project = "p"
        #expect(outbox.draft(.meeting).project == "p")
        #expect(self.outbox().project == "p")
        outbox.use(.init(space: "t", spaceName: "Home", projects: []))
        #expect(outbox.draft(.meeting).project == nil)
        #expect(outbox.draft(.meeting).space == "t")
    }

    @Test func messagesComeBackAsTheyWent() {
        let recording = WatchLink.Recording(id: UUID(), kind: .meeting, title: "A", startedAt: Date(timeIntervalSince1970: 5), space: "s", project: nil)
        #expect(WatchLink.read(WatchLink.Recording.self, from: WatchLink.message(recording)) == recording)
        #expect(WatchLink.receivedID(in: WatchLink.received(recording.id)) == recording.id)
        #expect(WatchLink.receivedID(in: [:]) == nil)
    }
}

@MainActor
struct RecorderTests {
    @Test func nothingIsRecordedBeforeThePersonAgrees() async {
        let defaults = UserDefaults(suiteName: UUID().uuidString)!
        let outbox = WatchOutbox(folder: .temporaryDirectory.appending(path: UUID().uuidString), defaults: defaults)
        let recorder = WatchRecorder(outbox: outbox, defaults: defaults)
        await recorder.start(.voiceNote)
        #expect(recorder.phase == .idle)
        #expect(recorder.waitsForConsent)
    }
}
