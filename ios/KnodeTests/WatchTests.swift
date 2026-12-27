import AVFoundation
import Foundation
import KnodeCore
import Testing
@testable import Knode

/// What the iPhone does with the recordings of the Apple Watch.
@MainActor
@Suite(.serialized)
struct WatchTests {
    private struct Mail {
        let folder: URL
        let mailbox: WatchMailbox
        init(_ test: borrowing TestLibrary) {
            folder = test.library.folder.deletingLastPathComponent().appending(path: "Rec")
            mailbox = WatchMailbox(folder: folder, defaults: UserDefaults(suiteName: UUID().uuidString)!)
        }
    }

    private func app(_ test: borrowing TestLibrary) async throws -> AppModel {
        test.library.settings.welcomed = true
        return try await AppModel.start(library: test.library)
    }

    /// Two seconds of sound as the watch writes it.
    private func sound(_ test: borrowing TestLibrary) throws -> URL {
        let url = try test.file("\(UUID().uuidString).aac", Data())
        let file = try AVAudioFile(forWriting: url, settings: [
            AVFormatIDKey: kAudioFormatMPEG4AAC, AVSampleRateKey: 24_000, AVNumberOfChannelsKey: 1, AVEncoderBitRateKey: 32_000,
        ])
        let buffer = try #require(AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: 48_000))
        buffer.frameLength = 48_000
        for i in 0..<48_000 { buffer.floatChannelData?[0][i] = sin(Float(i) / 12) * 0.2 }
        try file.write(from: buffer)
        return url
    }

    @Test func aRecordingGoesToTheSpaceAndProjectChosenOnTheWatch() async throws {
        let test = try TestLibrary(), app = try await app(test), mail = Mail(test)
        let work = try await test.library.create(named: "Work")
        app.reloadSpaces()
        let store = test.library.store(for: work)
        let project = try await store.createProject(named: "Oats")
        let recorder = RecordingModel(settings: test.library.settings, folder: mail.folder); recorder.app = app
        let start = Date(timeIntervalSince1970: 1_795_343_400)
        let recording = WatchLink.Recording(id: UUID(), kind: .meeting, title: "Walk", startedAt: start, space: work.id, project: project.id)
        #expect(try mail.mailbox.take(sound(test), recording))
        await recorder.recoverInterrupted()
        let saved = try #require(try await store.run { try $0.pendingRecordings() }.first)
        #expect(saved.title == "Walk")
        #expect(saved.kind == .meeting)
        #expect(saved.project == project.id)
        #expect(saved.startedAt == start.unixMilliseconds)
        #expect(try FileManager.default.contentsOfDirectory(atPath: mail.folder.path(percentEncoded: false)).isEmpty)
    }

    @Test func theSameOneSentTwiceIsOne() async throws {
        let test = try TestLibrary(), app = try await app(test), mail = Mail(test)
        let recorder = RecordingModel(settings: test.library.settings, folder: mail.folder); recorder.app = app
        let recording = WatchLink.Recording(id: UUID(), kind: .voiceNote, title: "Idea", startedAt: .now, space: nil, project: nil)
        #expect(try mail.mailbox.take(sound(test), recording))
        await recorder.recoverInterrupted()
        let id = try #require(try await app.store.recent().first { $0.node.kind == NodeKind.voiceMemo }).node.id
        // Deleted by the person before the watch heard the answer: it does not come back.
        _ = try await app.store.delete(id)
        #expect(try !mail.mailbox.take(sound(test), recording))
        await recorder.recoverInterrupted()
        #expect(try await app.store.recent().allSatisfy { $0.node.kind != NodeKind.voiceMemo })
    }

    @Test func aSpaceThatIsGoneLeavesItInTheOneOfTheWatch() async throws {
        let test = try TestLibrary(), app = try await app(test), mail = Mail(test)
        let work = try await test.library.create(named: "Work")
        app.reloadSpaces()
        test.library.settings.watchSpace = work.id
        #expect(app.watchSpace.id == work.id)
        let recorder = RecordingModel(settings: test.library.settings, folder: mail.folder); recorder.app = app
        let recording = WatchLink.Recording(id: UUID(), kind: .voiceNote, title: "Idea", startedAt: .now, space: "gone", project: "gone")
        #expect(try mail.mailbox.take(sound(test), recording))
        await recorder.recoverInterrupted()
        #expect(try await test.library.store(for: work).run { try $0.pendingRecordings() }.map(\.title) == ["Idea"])
    }

    /// iOS starts the app for a recording: going to the background closes the spaces while it is saved.
    @Test func oneThatComesInTheBackgroundIsSavedAndTheSpacesClose() async throws {
        let test = try TestLibrary(), app = try await app(test)
        let title = "Closed \(UUID().uuidString)"
        let recording = WatchLink.Recording(id: UUID(), kind: .voiceNote, title: title, startedAt: .now, space: nil, project: nil)
        // The app reads its own folder.
        #expect(try WatchMailbox(defaults: UserDefaults(suiteName: UUID().uuidString)!).take(sound(test), recording))
        app.enterBackground()
        await app.takeFromWatch()
        try await Task.sleep(for: .seconds(1))
        #expect(openFiles(under: test.library.folder.deletingLastPathComponent()).isEmpty)
        await app.becomeActive()
        #expect(try await app.store.recent().contains { $0.node.title == title })
    }
}
