import AVFoundation
import Foundation
import KnodeCore
import SQLite3
import SwiftUI
import Testing
@testable import Knode

/// Paths of the files of `folder` this process has open now.
func openFiles(under folder: URL) -> [String] {
    let name = folder.lastPathComponent
    var out: [String] = []
    for fd in Int32(0)..<2048 {
        var buffer = [CChar](repeating: 0, count: Int(MAXPATHLEN))
        if fcntl(fd, F_GETPATH, &buffer) != -1 {
            let path = buffer.withUnsafeBufferPointer { $0.baseAddress.map { String(validatingCString: $0) ?? "" } ?? "" }
            if path.contains(name), path.contains(".knode/") { out.append((path as NSString).lastPathComponent) }
        }
    }
    return out
}

/// What goes wrong on a phone: suspended apps, full disks, calls, spaces deleted meanwhile. Nothing a
/// person wrote or said may be lost.
@MainActor
@Suite(.serialized)
struct FailureTests {
    private func app(_ test: borrowing TestLibrary) async throws -> AppModel {
        test.library.settings.welcomed = true
        return try await AppModel.start(library: test.library)
    }
    private func root(_ l: SpaceLibrary) -> URL { l.folder.deletingLastPathComponent() }

    @Test func theBackgroundClosesTheSpace() async throws {
        let test = try TestLibrary(); let app = try await app(test)
        let made = try await app.store.create(title: "Plan", body: "a")
        let note = NoteModel(route: .note(made.id), app: app); await note.load()
        app.saveOpenNote = { await note.finish() }
        note.body = "typed"
        #expect(!openFiles(under: root(test.library)).isEmpty)
        app.enterBackground()
        try await Task.sleep(for: .seconds(2))
        #expect(openFiles(under: root(test.library)).isEmpty)
    }

    @Test func aNewNameLeavesNoSecondConnection() async throws {
        let test = try TestLibrary(); let app = try await app(test)
        let made = try await app.store.create(title: "Plan", body: "a")
        let note = NoteModel(route: .note(made.id), app: app); await note.load()
        app.saveOpenNote = { await note.finish() }
        app.setPerson("Grace")
        try await Task.sleep(for: .milliseconds(300))
        note.body = "typed"
        app.enterBackground()
        try await Task.sleep(for: .seconds(2))
        #expect(openFiles(under: root(test.library)).isEmpty)
    }

    @Test func theScreensDoNotOpenTheSpaceAgainInTheBackground() async throws {
        let test = try TestLibrary(); let app = try await app(test)
        let made = try await app.store.create(title: "Plan", body: "a")
        let scene = try #require(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let window = UIWindow(windowScene: scene)
        window.rootViewController = UIHostingController(rootView: RootView().environment(app).knodeStyle())
        window.makeKeyAndVisible()
        app.route = .note(made.id)
        try await Task.sleep(for: .seconds(2))
        app.toggleEditing?()
        try await Task.sleep(for: .seconds(2))
        func find(_ v: UIView) -> UITextView? { if let t = v as? UITextView, t.accessibilityIdentifier == "body" { return t }; for s in v.subviews { if let f = find(s) { return f } }; return nil }
        let text = try #require(find(window))
        text.insertText("typed ")
        app.enterBackground()
        try await Task.sleep(for: .seconds(3))
        #expect(openFiles(under: root(test.library)).isEmpty)
        window.isHidden = true; window.rootViewController = nil
    }

    @Test func typingWhileTheTranscriptArrivesKeepsBoth() async throws {
        let test = try TestLibrary(); let app = try await app(test)
        let folder = root(test.library).appending(path: "Rec"); try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let recorder = RecordingModel(settings: test.library.settings, folder: folder, transcriber: SlowTranscriber()); recorder.app = app
        try noise(at: folder.appending(path: "one.aac"), seconds: 2)
        let slip = RecordingModel.Slip(kind: .voiceNote, space: app.space.id, project: nil, title: "Idea", startedAt: .now)
        try JSONEncoder().encode(slip).write(to: folder.appending(path: "one.json"))
        await recorder.recoverInterrupted()
        let id = try #require(try await app.store.recent().first { $0.node.kind == NodeKind.voiceMemo }).node.id
        let note = NoteModel(route: .note(id), app: app); await note.load()
        let work = Task { await recorder.processPending() }
        try await Task.sleep(for: .milliseconds(500))
        note.body += "\nmy own words"     // typed just before the transcript lands at 1 s
        await work.value
        let linked = try await app.store.node(id).body
        await note.load()                 // what `.task(id: revision)` does
        await note.save()                 // what the pause does
        let after = try await app.store.node(id).body
        #expect(linked.contains("[[") && after.contains("ranscript"))
    }

    @Test func whatWaitsItsTurnStopsWithTheRest() async throws {
        let test = try TestLibrary(); let app = try await app(test)
        let folder = root(test.library).appending(path: "Rec"); try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let recorder = RecordingModel(settings: test.library.settings, folder: folder, transcriber: SlowTranscriber()); recorder.app = app
        try noise(at: folder.appending(path: "one.aac"), seconds: 2)
        let slip = RecordingModel.Slip(kind: .voiceNote, space: app.space.id, project: nil, title: "Idea", startedAt: .now)
        try JSONEncoder().encode(slip).write(to: folder.appending(path: "one.json"))
        await recorder.recoverInterrupted()
        let first = Task { await recorder.processPending() }
        try await Task.sleep(for: .milliseconds(200))
        let second = Task { await recorder.processPending() }
        try await Task.sleep(for: .milliseconds(200))
        await recorder.pauseProcessing()
        await first.value; await second.value
        #expect(try await app.store.run { try $0.pendingRecordings() }.count == 1, "Nothing went on after leaving the app.")
        await recorder.processPending()
        #expect(try await app.store.run { try $0.pendingRecordings() }.isEmpty)
    }

    @Test func aFailedSaveKeepsTheText() async throws {
        let test = try TestLibrary(); let app = try await app(test)
        let made = try await app.store.create(title: "Plan", body: "old")
        var db: OpaquePointer?
        #expect(sqlite3_open(app.space.url.appending(path: "knode.db").path(percentEncoded: false), &db) == SQLITE_OK)
        #expect(sqlite3_exec(db, "BEGIN IMMEDIATE", nil, nil, nil) == SQLITE_OK)
        do {
            let note = NoteModel(route: .note(made.id), app: app); await note.load()
            note.body = "a long new paragraph"
            await note.finish()          // back button, or another space
            print("R4 dirty after finish:", note.isDirty, "error:", app.error ?? "-")
        }
        #expect(app.error?.contains("Plan") == true)
        sqlite3_exec(db, "ROLLBACK", nil, nil, nil); sqlite3_close(db)
        try await Task.sleep(for: .seconds(2))
        let again = NoteModel(route: .note(made.id), app: app); await again.load()
        #expect(again.body == "a long new paragraph")
    }

    @Test func theCommentOfAShareGoesOnTheFirstItemSaved() async throws {
        let test = try TestLibrary(); let store = try await test.store()
        let image = UIGraphicsImageRenderer(size: .init(width: 20, height: 20)).pngData { UIColor.red.setFill(); $0.fill(.init(x: 0, y: 0, width: 20, height: 20)) }
        let good = try test.file("good.png", image)
        let bad = root(test.library).appending(path: "gone.jpg")
        let report = await Saver(store: store).save([.file(bad), .file(good)], comment: "Ada's birthday")
        #expect(try await store.search("birthday").isEmpty == false)
        #expect(report.savedComment)
        // Only what failed is offered again.
        #expect(report.failed == [.file(bad)])
    }

    @Test func ticksTheTaskThatWasTapped() {
        let text = "- [ ] \n- [ ] milk\n- [ ] bread"
        #expect(TaskList.toggle(0, in: text) == "- [ ] \n- [x] milk\n- [ ] bread")
    }

    @Test func aRecordingGoesOnWhenTheAudioSessionIsTaken() async throws {
        let test = try TestLibrary(); let app = try await app(test)
        test.library.settings.recordingConsent = true
        let folder = root(test.library).appending(path: "Rec")
        let recorder = RecordingModel(settings: test.library.settings, folder: folder, transcriber: SlowTranscriber()); recorder.app = app
        try await recorder.start(.voiceNote, title: "x", in: app.space, project: nil)
        try await Task.sleep(for: .seconds(2))
        let file = try #require(FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil).first { $0.pathExtension == "aac" })
        func size() -> Int { (try? FileManager.default.attributesOfItem(atPath: file.path())[.size] as? Int) ?? -1 }
        func seconds() -> Double { (try? AVAudioFile(forReading: file)).map { Double($0.length) / $0.fileFormat.sampleRate } ?? -1 }
        // A Mac that gives the simulator no microphone records silence, which takes next to nothing.
        let hears = size() > 4_000
        try AVAudioSession.sharedInstance().setCategory(.playback, mode: .spokenAudio)
        try AVAudioSession.sharedInstance().setActive(true)
        try await Task.sleep(for: .seconds(1))
        let b = (recorder.elapsed, size(), seconds())
        try await Task.sleep(for: .seconds(12))
        let c = (recorder.elapsed, size(), seconds())
        #expect(c.0 > b.0 + 2)
        // The file is what counts: the clock goes on without a microphone.
        #expect(b.2 > 0)
        // It takes the microphone back once nothing has come for 4 seconds.
        #expect(c.2 > b.2 + 6)
        if hears { #expect(c.1 > b.1 + 30_000) }
        #expect(recorder.phase == .recording)
        recorder.discard()
    }

    @Test func aRecordingOfADeletedSpaceGoesToTheOpenOne() async throws {
        let test = try TestLibrary(); let app = try await app(test)
        let other = try await test.library.create(named: "Work")
        let folder = root(test.library).appending(path: "Rec"); try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let recorder = RecordingModel(settings: test.library.settings, folder: folder, transcriber: SlowTranscriber()); recorder.app = app
        try noise(at: folder.appending(path: "one.aac"), seconds: 1)
        try JSONEncoder().encode(RecordingModel.Slip(kind: .meeting, space: other.id, project: nil, title: "M", startedAt: .now)).write(to: folder.appending(path: "one.json"))
        try test.library.remove(other)
        await recorder.recoverInterrupted()
        #expect(try await app.store.recent().isEmpty == false)
    }

    @Test func theTitleOfADraftFollowsItsFirstLine() async throws {
        let test = try TestLibrary(); let app = try await app(test)
        let note = NoteModel(route: .draft(UUID(), title: "", section: .recent), app: app)
        note.body = "Buy fl"
        await note.save(); await note.load()
        note.body = "Buy flowers for Ada"
        await note.finish()
        #expect(try await app.store.recent().first?.node.title == "Buy flowers for Ada")
    }

    @Test func textOfAFailedSaveSurvivesTheAppBeingEnded() async throws {
        let test = try TestLibrary(); let app = try await app(test)
        let made = try await app.store.create(title: "Plan", body: "old")
        let kept = UnsavedNote(id: UUID(), space: app.space.id, node: made.id, title: "Plan", body: "old\nnew", baseTitle: "Plan", baseBody: "old", section: .recent)
        let draft = UnsavedNote(id: UUID(), space: app.space.id, node: nil, title: "Loom", body: "It weaves", baseTitle: "", baseBody: "", section: .tag("trip"))
        app.unsaved.keep(kept)
        app.unsaved.keep(draft)
        // Someone else wrote to the note before the app came back.
        try await app.store.update(made.id, body: "first\nold")

        let next = try await AppModel.start(library: test.library)
        #expect(next.unsaved.failed.count == 2)
        await next.retryUnsaved()
        #expect(next.unsaved.notes.isEmpty)
        #expect(try await next.store.node(made.id).body == "first\nold\nnew")
        #expect(try await next.store.notes(tagged: "trip").map(\.node.title) == ["Loom"])
        #expect(try FileManager.default.contentsOfDirectory(atPath: test.library.unsaved.path(percentEncoded: false)).isEmpty)
    }

    @Test func textTypedInANoteDeletedMeanwhileBecomesANewOne() async throws {
        let test = try TestLibrary(); let app = try await app(test)
        let made = try await app.store.create(title: "Plan", body: "old")
        let note = NoteModel(route: .note(made.id), app: app); await note.load()
        note.body = "old and much more"
        _ = try await app.store.delete(made.id)
        await note.finish()
        #expect(try await app.store.recent().map(\.excerpt) == ["old and much more"])
        #expect(!note.isMissing)
    }

    @Test func callsWaitWhileTheAppIsSuspended() async throws {
        let test = try TestLibrary(); let app = try await app(test); let store = app.store
        app.enterBackground()
        try await Task.sleep(for: .milliseconds(500))
        let late = Task { try await store.create(title: "Late", body: "") }
        try await Task.sleep(for: .milliseconds(300))
        #expect(openFiles(under: root(test.library)).isEmpty)
        await app.becomeActive()
        _ = try await late.value
        #expect(try await store.recent().map(\.node.title) == ["Late"])
        // Gone and back at once: the space must not stay closed.
        app.enterBackground()
        await app.becomeActive()
        try await Task.sleep(for: .milliseconds(300))
        #expect(try await store.recent().count == 1)
    }

    @Test func aLongRecordingIsKeptUnderTheLimit() async throws {
        let test = try TestLibrary()
        let file = root(test.library).appending(path: "long.aac")
        try noise(at: file, seconds: 60)
        func size(_ url: URL) throws -> Int { try #require(url.resourceValues(forKeys: [.fileSizeKey]).fileSize) }
        // What it records is kept as it is, not written again larger.
        let whole = try await AudioFiles.compact(file, under: Saver.maxFileSize)
        #expect(try size(whole) < size(file) * 11 / 10)
        let limit = 300_000
        let small = try await AudioFiles.compact(file, under: limit)
        #expect(try size(small) <= limit)
        #expect(try await abs(AVURLAsset(url: small).load(.duration).seconds - 60) < 1)
    }

    @Test func aRecordingThatCannotBeSavedIsListed() async throws {
        let test = try TestLibrary(); let app = try await app(test)
        let folder = root(test.library).appending(path: "Rec"); try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let recorder = RecordingModel(settings: test.library.settings, folder: folder, transcriber: SlowTranscriber()); recorder.app = app
        try noise(at: folder.appending(path: "one.aac"), seconds: 1)
        try JSONEncoder().encode(RecordingModel.Slip(kind: .meeting, space: app.space.id, project: "not a project", title: "Engine", startedAt: .now)).write(to: folder.appending(path: "one.json"))
        await recorder.recoverInterrupted()
        #expect(recorder.stuck.map(\.title) == ["Engine"])
        #expect(app.error?.contains("Engine") == true)
        app.error = nil
        await recorder.recoverInterrupted()
        // Said once, listed until it is dealt with.
        #expect(app.error == nil && recorder.stuck.count == 1)
        recorder.delete(recorder.stuck[0])
        #expect(try FileManager.default.contentsOfDirectory(atPath: folder.path()).isEmpty)
    }

    private func noise(at url: URL, seconds: Int) throws {
        let file = try AVAudioFile(forWriting: url, settings: [AVFormatIDKey: kAudioFormatMPEG4AAC, AVSampleRateKey: 44_100, AVNumberOfChannelsKey: 1, AVEncoderBitRateKey: 64_000])
        let format = try #require(AVAudioFormat(standardFormatWithSampleRate: 44_100, channels: 1))
        for s in 0..<seconds {
            let buffer = try #require(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 44_100)); buffer.frameLength = 44_100
            for f in 0..<44_100 { buffer.floatChannelData?[0][f] = (sin(Float(s * 44_100 + f) * 0.06) + Float.random(in: -0.5...0.5)) * 0.3 }
            try file.write(from: buffer)
        }
        file.close()
    }
}

private struct SlowTranscriber: Transcriber {
    func transcribe(_ tracks: [RecordedTrack], locale: Locale?, progress: @escaping @Sendable (Double) -> Void) async throws -> Transcript {
        try await Task.sleep(for: .seconds(1))
        return Transcript(locale: "en-GB", segments: [TranscriptSegment(startMs: 0, endMs: 900, speaker: nil, text: "It weaves algebraic patterns.")])
    }
}
