import AVFoundation
import Foundation
import KnodeCore
import Testing
import UIKit
@testable import Knode

@MainActor
private final class FakeActivities: RecordingActivities {
    enum Call: Equatable { case start(String), say(String, RecordingAttributes.ContentState.Step, alerts: Bool), end(String, RecordingAttributes.ContentState.Step?) }

    var isAllowed = true
    var refuses = false
    var shown: [String] = []
    var calls: [Call] = []
    var states: [RecordingAttributes.ContentState] = []
    var until: Date?
    var title = ""

    /// The states it went through, without the times it was told the same.
    var steps: [RecordingAttributes.ContentState.Step] {
        states.map(\.step).reduce(into: []) { if $0.last != $1 { $0.append($1) } }
    }

    func start(_ attributes: RecordingAttributes, _ state: RecordingAttributes.ContentState, until: Date?) throws {
        if refuses { throw CancellationError() }
        shown.append(attributes.recording)
        title = attributes.title
        calls.append(.start(attributes.recording))
        states.append(state)
        self.until = until
    }

    func update(_ recording: String, _ state: RecordingAttributes.ContentState, until: Date?, alerts: Bool) async {
        guard shown.contains(recording) else { return }
        calls.append(.say(recording, state.step, alerts: alerts))
        states.append(state)
        self.until = until
    }

    func end(_ recording: String, _ state: RecordingAttributes.ContentState?, after: TimeInterval) async {
        shown.removeAll { $0 == recording }
        calls.append(.end(recording, state?.step))
    }

    func endNow(_ recording: String, _ state: RecordingAttributes.ContentState, after: TimeInterval) {
        shown.removeAll { $0 == recording }
        calls.append(.end(recording, state.step))
    }
}

@MainActor
private final class FakeNotices: RecordingTelling {
    var said: [String] = []
    var asked = 0
    func ask() { asked += 1 }
    func paused(_ title: String) { said.append("paused") }
    func forgetPause() { said.removeAll { $0 == "paused" } }
    func stopped(_ title: String) { said.append("stopped") }
    func kept(_ title: String) { said.append("kept") }
    func text(of title: String, in note: RecordingAttributes.Note, isReady: Bool) { said.append(isReady ? "text \(title)" : "no text \(title)") }
}

private struct WordsTranscriber: Transcriber {
    var fails = false
    func transcribe(_ tracks: [RecordedTrack], locale: Locale?, progress: @escaping @Sendable (Double) -> Void) async throws -> Transcript {
        if fails { throw CocoaError(.fileReadCorruptFile) }
        progress(0.5)
        return Transcript(locale: "en-GB", segments: [TranscriptSegment(startMs: 0, endMs: 900, speaker: nil, text: "It weaves.")])
    }
}

/// What a recording shows outside the app, with the real recorder and microphone of the simulator.
@MainActor
@Suite(.serialized)
struct RecordingLiveTests {
    @MainActor private final class Bench {
        let app: AppModel
        let recorder: RecordingModel
        let activities: FakeActivities
        let notices = FakeNotices()
        let live: RecordingLive
        var isInFront = true
        let folder: URL

        init(_ test: borrowing TestLibrary, fails: Bool = false, activities: FakeActivities = FakeActivities()) async throws {
            test.library.settings.welcomed = true
            test.library.settings.recordingConsent = true
            app = try await AppModel.start(library: test.library)
            self.activities = activities
            live = RecordingLive(activities: activities, goodbye: .zero)
            folder = test.library.folder.deletingLastPathComponent().appending(path: "Rec")
            let front = Front()
            recorder = RecordingModel(settings: test.library.settings, folder: folder, transcriber: WordsTranscriber(fails: fails), notices: notices, live: live) { front.bench?.isInFront ?? true }
            recorder.app = app
            front.bench = self
        }

        func start() async throws {
            try await recorder.start(.voiceNote, title: "Idea", in: app.space, project: nil)
            try await Task.sleep(for: .milliseconds(1_500))
        }

        /// Waits until the text of the recording is done and the activity said goodbye.
        func finished() async throws {
            for _ in 0..<100 where live.recording != nil { try await Task.sleep(for: .milliseconds(100)) }
            await live.settled()
        }

        func interrupt(_ type: AVAudioSession.InterruptionType, goesOn: Bool = false) async throws {
            var info: [AnyHashable: Any] = [AVAudioSessionInterruptionTypeKey: type.rawValue]
            if goesOn { info[AVAudioSessionInterruptionOptionKey] = AVAudioSession.InterruptionOptions.shouldResume.rawValue }
            NotificationCenter.default.post(name: AVAudioSession.interruptionNotification, object: nil, userInfo: info)
            try await Task.sleep(for: .milliseconds(200))
            await live.told()
        }
    }

    @MainActor private final class Front { weak var bench: Bench? }

    @Test func fromTheStartToTheText() async throws {
        let test = try TestLibrary(); let bench = try await Bench(test)
        try await bench.start()
        #expect(bench.activities.title == "Idea")
        #expect(bench.activities.states[0].clock != nil)
        // It says until when it can be believed.
        #expect(bench.activities.until.map { $0 > .now } == true)
        bench.recorder.pause()
        await bench.live.told()
        let paused = try #require(bench.activities.states.last)
        #expect(paused.step == .paused && paused.clock == nil && paused.seconds > 0.5)
        // The app may sleep while it is paused, and it is still true.
        #expect(bench.activities.until == nil)
        try await Task.sleep(for: .seconds(1))
        #expect(bench.recorder.resume())
        await bench.live.told()
        // The clock leaves the pause out.
        let clock = try #require(bench.activities.states.last?.clock)
        #expect(abs(-clock.timeIntervalSinceNow - paused.seconds) < 0.7)
        let note = try #require(await bench.recorder.stop())
        try await bench.finished()
        #expect(bench.activities.steps == [.recording, .paused, .recording, .saving, .writing, .saved])
        #expect(bench.activities.states.last?.hasText == true)
        #expect(bench.activities.states.last?.note == RecordingAttributes.Note(space: bench.app.space.id, id: note))
        #expect(bench.activities.shown.isEmpty)
        // In front, nothing but the question whether it may tell them later.
        #expect(bench.notices.said.isEmpty && bench.notices.asked == 1)
    }

    @Test func aCallPausesItAndItGoesOn() async throws {
        let test = try TestLibrary(); let bench = try await Bench(test)
        try await bench.start()
        bench.isInFront = false
        try await bench.interrupt(.began)
        #expect(bench.recorder.phase == .paused && bench.recorder.wasInterrupted)
        let id = try #require(bench.live.recording)
        // The activity lights the screen up, so there is no notice too.
        #expect(bench.activities.calls.last == .say(id, .interrupted, alerts: true))
        #expect(bench.notices.said.isEmpty)
        try await bench.interrupt(.ended, goesOn: true)
        #expect(bench.recorder.phase == .recording)
        #expect(bench.activities.calls.last == .say(id, .recording, alerts: false))
        bench.recorder.discard()
        await bench.live.settled()
        #expect(bench.activities.calls.last == .end(id, nil))
        #expect(bench.activities.shown.isEmpty)
    }

    @Test func stoppedFromTheLockScreenItIsSavedAndTold() async throws {
        let test = try TestLibrary(); let bench = try await Bench(test)
        try await bench.start()
        bench.isInFront = false
        // The spaces are closed while the app is away.
        bench.app.enterBackground()
        try await Task.sleep(for: .seconds(1))
        #expect(test.library.gate.isClosed)
        let note = try #require(await bench.recorder.stop())
        try await bench.finished()
        #expect(bench.notices.said == ["text Idea"] && bench.notices.asked == 0)
        #expect(bench.activities.steps.last == .saved)
        try await Task.sleep(for: .milliseconds(500))
        // And closed again when it is done, so iOS can suspend the app.
        #expect(test.library.gate.isClosed)
        #expect(openFiles(under: test.library.folder.deletingLastPathComponent()).isEmpty)
        await bench.app.becomeActive()
        #expect(try await bench.app.store.recent().contains { $0.id == note })
    }

    @Test func aFailureSavesItAndSaysSo() async throws {
        let test = try TestLibrary(); let bench = try await Bench(test, fails: true)
        try await bench.start()
        bench.isInFront = false
        NotificationCenter.default.post(name: AVAudioSession.mediaServicesWereResetNotification, object: nil)
        for _ in 0..<50 where bench.recorder.phase != .idle || bench.live.recording != nil { try await Task.sleep(for: .milliseconds(100)) }
        await bench.live.settled()
        #expect(bench.activities.steps == [.recording, .saving, .writing, .saved])
        #expect(bench.activities.states.last?.hasText == false)
        #expect(bench.notices.said == ["stopped", "no text Idea"])
        #expect(try await bench.app.store.recent().contains { $0.node.title == "Idea" })
    }

    @Test func withoutLiveActivitiesItRecordsTheSame() async throws {
        let test = try TestLibrary(); let activities = FakeActivities(); activities.isAllowed = false
        let bench = try await Bench(test, activities: activities)
        #expect(!bench.recorder.canStartOutside)
        try await bench.start()
        #expect(bench.recorder.phase == .recording)
        // Nothing else will tell them of a pause.
        #expect(bench.notices.asked == 1)
        bench.isInFront = false
        try await bench.interrupt(.began)
        #expect(bench.notices.said == ["paused"])
        try await bench.interrupt(.ended, goesOn: true)
        #expect(bench.notices.said.isEmpty)
        #expect(await bench.recorder.stop() != nil)
        #expect(bench.activities.calls.isEmpty)
    }

    @Test func oneTheSystemRefusesDoesNotStopIt() async throws {
        let test = try TestLibrary(); let activities = FakeActivities(); activities.refuses = true
        let bench = try await Bench(test, activities: activities)
        try await bench.start()
        #expect(bench.recorder.phase == .recording && bench.live.recording == nil)
        bench.recorder.discard()
    }

    @Test func aNewStartPutsRightWhatACrashLeft() async throws {
        let test = try TestLibrary(); let activities = FakeActivities()
        let bench = try await Bench(test, activities: activities)
        try await bench.start()
        let cut = try #require(bench.live.recording)
        // Another app over the same folder, as after a crash: the first one says nothing more.
        activities.shown.append("gone")
        let live = RecordingLive(activities: activities, goodbye: .zero)
        let next = RecordingModel(settings: test.library.settings, folder: bench.folder, transcriber: WordsTranscriber(), notices: bench.notices, live: live) { true }
        next.app = bench.app
        #expect(next.reconcile())
        await live.settled()
        // The one with no sound left goes at once, and the other says that it is being saved.
        #expect(activities.shown == [cut])
        #expect(activities.calls.suffix(2).contains(.end("gone", nil)))
        #expect(activities.states.last?.step == .saving)
        await next.recoverInterrupted()
        await live.settled()
        #expect(activities.shown.isEmpty)
        #expect(activities.calls.last == .end(cut, .saved))
        #expect(!next.reconcile())
        bench.recorder.discard()
    }

    @Test func closingTheAppLeavesNothingThatSaysItRecords() async throws {
        let test = try TestLibrary(); let bench = try await Bench(test)
        try await bench.start()
        let id = try #require(bench.live.recording)
        NotificationCenter.default.post(name: UIApplication.willTerminateNotification, object: nil)
        #expect(bench.activities.calls.last == .end(id, .cut))
        // The sound waits for the next start.
        #expect(try FileManager.default.contentsOfDirectory(atPath: bench.folder.path()).contains("\(id).aac"))
        bench.recorder.discard()
    }

    @Test func withoutConsentTheControlOpensTheApp() async throws {
        let test = try TestLibrary(); let bench = try await Bench(test)
        #expect(bench.recorder.canStartOutside)
        test.library.settings.recordingConsent = false
        #expect(!bench.recorder.canStartOutside)
        #expect(await !bench.app.startVoiceNote())
        await bench.app.startVoiceNoteInApp()
        #expect(bench.app.sheet == .record && bench.app.recorder.phase == .idle)
    }
}

/// The same without a microphone.
@MainActor
struct RecordingActivityTests {
    @Test func everyStateInOrder() async throws {
        let activities = FakeActivities(); let live = RecordingLive(activities: activities, goodbye: .zero)
        #expect(live.start("one", .voiceNote, title: String(repeating: "a", count: 5_000)))
        #expect(activities.title.count == 200)
        live.stillRecording(1)
        live.interrupted(4, alerts: true)
        live.recording(4)
        live.saving()
        live.writing(.init(space: "s", id: "n"))
        live.wrote(0.01)
        live.wrote(0.5)
        live.saved(hasText: true)
        await live.settled()
        // Neither the second that passed nor the little that was written is worth telling.
        #expect(activities.states.map(\.step) == [.recording, .interrupted, .recording, .saving, .writing, .writing, .saved])
        #expect(activities.states.allSatisfy { ($0.clock != nil) == ($0.step == .recording) })
        #expect(activities.shown.isEmpty && live.recording == nil)
        // Nothing more to say about it.
        live.paused(9)
        live.saved(hasText: false)
        await live.settled()
        #expect(activities.states.count == 7)
    }

    @Test func oneThatCouldNotBeSavedSaysSo() async throws {
        let activities = FakeActivities(); let live = RecordingLive(activities: activities, goodbye: .zero)
        live.start("one", .voiceNote, title: "One")
        live.saving()
        live.kept()
        await live.settled()
        #expect(activities.calls.last == .end("one", .kept))
    }

    @Test func aNewRecordingLetsTheLastOneGo() async throws {
        let activities = FakeActivities(); let live = RecordingLive(activities: activities, goodbye: .zero)
        live.start("one", .voiceNote, title: "One")
        live.saving()
        live.writing(.init(space: "s", id: "n"))
        live.start("two", .meeting, title: "Two")
        live.paused(3)
        await live.settled()
        #expect(activities.shown == ["two"])
        #expect(activities.calls.contains(.end("one", .saved)) && activities.calls.contains(.say("two", .paused, alerts: false)))
    }

    @Test func theLinkOfANoteComesBack() {
        let note = RecordingAttributes.Note(space: "a b&c", id: "01J=/?")
        #expect(KnodeLink.note(from: KnodeLink.note(note)) == note)
        #expect(KnodeLink.note(from: KnodeLink.recording) == nil)
    }
}
