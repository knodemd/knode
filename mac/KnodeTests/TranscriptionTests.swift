import AppKit
import AVFoundation
import Foundation
import SwiftUI
import Testing
@testable import Knode

/// The parts of transcription that do not need a speech model: the person's words, moments, the
/// optional model's download, the samples Whisper reads, the languages, and playing.
@MainActor
struct TranscriptionTests {
    private func folder() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appending(path: "knode-transcription-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    /// A tone, then silence, then the tone again, at 48 kHz.
    private func writeAudio(to url: URL, tone: Double = 1, silence: Double = 1) throws {
        let format = AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 1)!
        let file = try AVAudioFile(forWriting: url, settings: format.settings)
        let count = Int((tone * 2 + silence) * 48_000)
        let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(count))!
        buffer.frameLength = AVAudioFrameCount(count)
        for index in 0..<count {
            let time = Double(index) / 48_000
            let quiet = time >= tone && time < tone + silence
            buffer.floatChannelData![0][index] = quiet ? 0 : Float(0.2 * sin(2 * .pi * 440 * time))
        }
        try file.write(from: buffer)
    }

    // MARK: Your words

    private func words(_ list: [(String, Int, Int)]) -> [HeardWord] {
        list.map { HeardWord(text: $0.0, startMs: $0.1, endMs: $0.2) }
    }

    @Test func theWordsHeardReplaceWhatWasWrittenAtThatMoment() {
        let written = words([("Ada ", 0, 300), ("met ", 300, 500), ("Zethrov ", 500, 900), ("asked ", 900, 1200), ("about ", 1200, 1500), ("bridal.", 1500, 2000)])
        let dictated = words([("Ada ", 0, 300), ("met ", 300, 500), ("Zethro ", 510, 880), ("Vask ", 890, 1190), ("about ", 1200, 1500), ("Brightle", 1500, 1980)])
        let heard = Vocabulary.heard(["Brightle", "Zethro Vask", "Nobody"], in: dictated)
        #expect(heard.map(\.text) == ["Zethro Vask", "Brightle"])
        let fixed = Vocabulary.correct(written, with: heard)
        #expect(fixed.map(\.text).joined() == "Ada met Zethro Vask about Brightle.")
        #expect(fixed[2].startMs == 500 && fixed[2].endMs == 1200, "The times stay.")
    }

    @Test func aNameOfTwoWordsIsHeardAsOneRunOrAsTwo() {
        let one = [HeardWord(text: "met ", startMs: 0, endMs: 200), HeardWord(text: "Zethro Vask ", startMs: 200, endMs: 900)]
        let two = [HeardWord(text: "Zethro ", startMs: 200, endMs: 500), HeardWord(text: "Vask.", startMs: 500, endMs: 900)]
        for stream in [one, two] {
            #expect(Vocabulary.heard(["Zethro Vask"], in: stream) == [HeardWord(text: "Zethro Vask", startMs: 200, endMs: 900)])
        }
        #expect(Vocabulary.heard(["Zethro"], in: one).isEmpty)
    }

    @Test func aWordThatSoundsNothingLikeWhatWasWrittenIsLeftOut() {
        let written = words([("the ", 0, 200), ("weather", 200, 700)])
        #expect(Vocabulary.correct(written, with: words([("Knodeon", 200, 700)])) == written)
        #expect(Vocabulary.correct(written, with: words([("weather", 5000, 5700)])) == written)
    }

    @Test func wordsAreReadOneALineEachOnce() {
        #expect(Vocabulary.parse(" Ada \nada\n\nGrace Hopper, COBOL\n") == ["Ada", "Grace Hopper", "COBOL"])
        #expect(Vocabulary.parse((0..<200).map(String.init).joined(separator: "\n")).count == Vocabulary.limit)
    }

    @Test func sentencesEndAtStopsAndAtPauses() {
        let heard = words([("Hello. ", 0, 400), ("We ", 500, 600), ("agreed ", 600, 900), ("later", 4000, 4300)])
        let sentences = HeardWord.sentences(heard)
        #expect(sentences.map(\.text) == ["Hello.", "We agreed", "later"])
        #expect(sentences.map(\.startMs) == [0, 500, 4000])
    }

    // MARK: Moments

    @Test func momentsAreReadFromTranscriptsAndLinks() throws {
        #expect(Moment.milliseconds("01:02:03") == 3_723_000)
        #expect(Moment.text(3_723_900) == "01:02:03")
        #expect(Moment.milliseconds("10:30") == nil)
        #expect(Moment.milliseconds("00:99:00") == nil)
        #expect(Moment.split("Transcript of Planning#00:00:12").title == "Transcript of Planning")
        #expect(Moment.split("Transcript of Planning#00:00:12").milliseconds == 12_000)
        #expect(Moment.split("Issue #42").title == "Issue #42")

        let turn = Moment.linked("**Me** (00:12:03): See you at 10:30.")
        #expect(turn == "**Me** ([00:12:03](knode-moment:00:12:03)): See you at 10:30.")
        let link = try #require(InlineMarkdown.render(turn).runs.compactMap(\.link).first)
        #expect(Moment.milliseconds(of: link) == 723_000)
        #expect(Moment.linked("Nothing here (00:12:03): x") == "Nothing here (00:12:03): x")
    }

    @Test func playsTheTracksTogetherFromAMoment() async throws {
        let folder = try folder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let long = folder.appending(path: "a.caf"), short = folder.appending(path: "b.caf")
        try writeAudio(to: long, tone: 2)
        try writeAudio(to: short)
        // As in a space, the files have no extension.
        let blob = folder.appending(path: "blob")
        try FileManager.default.moveItem(at: long, to: blob)
        let player = RecordingPlayer()
        await player.load(PlayableAudio(tracks: [("system.caf", blob), ("microphone.caf", short)]))
        #expect(player.isReady, "\(player.errorMessage ?? "")")
        #expect(abs(player.duration - 5000) < 50)
        player.seek(to: 1200)
        #expect(player.position == 1200)
        player.seek(to: 99_000)
        #expect(player.position == player.duration)
        player.close()
        #expect(!player.isReady)

        try Data("not audio".utf8).write(to: folder.appending(path: "bad"))
        await player.load(PlayableAudio(tracks: [("bad.m4a", folder.appending(path: "bad"))]))
        #expect(!player.isReady && player.errorMessage != nil)
    }

    // MARK: The optional model

    private func model(_ data: Data, at url: URL, sha256: String? = nil) async throws -> SpeechModelFile {
        try data.write(to: url)
        let sum = try await SpeechModelStore.sha256(of: url)
        return SpeechModelFile(name: "Test", file: "test.bin", url: url, size: Int64(data.count), sha256: sha256 ?? sum)
    }

    @Test func theModelIsUsedOnlyOnceItsChecksumIsRight() async throws {
        let folder = try folder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let home = KnodeHome(url: folder.appending(path: "home", directoryHint: .isDirectory))
        let file = try await model(Data(repeating: 7, count: 100_000), at: folder.appending(path: "source"))

        let store = SpeechModelStore(model: file, home: home)
        #expect(store.state == .missing, "Nothing is downloaded until the person asks.")
        store.download()
        #expect(store.isBusy)
        await store.wait()
        #expect(store.state == .ready)
        #expect(SpeechModelStore(model: file, home: home).state == .ready, "It is found again.")
        try store.remove()
        #expect(store.state == .missing && !FileManager.default.fileExists(atPath: store.location.path))

        var wrong = file
        wrong.sha256 = String(repeating: "0", count: 64)
        let refused = SpeechModelStore(model: wrong, home: home)
        refused.download()
        await refused.wait()
        #expect(refused.state == .failed(SpeechModelError.wrongFile.localizedDescription))
        let left = try FileManager.default.contentsOfDirectory(atPath: refused.location.deletingLastPathComponent().path)
        #expect(left.isEmpty, "Neither the model nor the partial download is kept.")
    }

    // MARK: Whisper's audio

    @Test func readsAudioAsWhisperTakesItAndFindsTheSilence() throws {
        let folder = try folder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let url = folder.appending(path: "a.caf")
        try writeAudio(to: url)
        let reader = try SampleReader(AVAudioFile(forReading: url))
        #expect(abs(reader.duration - 3) < 0.01)
        let first = try reader.read(seconds: 2)
        let rest = try reader.read(seconds: 10)
        #expect(first.count == 32_000)
        #expect(abs(first.count + rest.count - 48_000) < 200)
        #expect(reader.isAtEnd)
        let samples = first + rest
        #expect(!SampleReader.isSilent(samples))
        #expect(SampleReader.isSilent(samples, from: 1100, to: 1900))
        #expect((16_000...32_000).contains(SampleReader.quietMoment(in: samples)))
    }

    // MARK: Languages

    @Test func aLanguageNobodyKnowsHereAsksForTheModel() async throws {
        let transcriber = DeviceTranscriber(words: { [] }, preferredLanguages: { ["en-US"] }, whisperModel: { nil })
        await #expect(throws: TranscriptionError.needsModel("Basque")) {
            _ = try await transcriber.transcribe([], locale: Locale(identifier: "eu"), progress: { _ in })
        }
        await #expect(throws: TranscriptionError.unsupportedLocale("ie")) {
            _ = try await transcriber.transcribe([], locale: Locale(identifier: "ie"), progress: { _ in })
        }
        #expect(DeviceTranscriber.speaksUnknownLanguage(["en-US", "eu-ES"], known: [Locale(identifier: "en-US")]))
        #expect(!DeviceTranscriber.speaksUnknownLanguage(["en-GB"], known: [Locale(identifier: "en-US")]))
        #expect(DeviceTranscriber.locale(for: Locale(identifier: "es"), preferred: ["en-US", "es-MX"]).identifier(.bcp47) == "es-MX")
    }

    @Test func theLanguagesToChooseStartWithThePersonsOwn() async {
        let languages = await DeviceTranscriber.languages(preferred: ["es-ES", "en-US", "es-MX"])
        #expect(languages.own.map { $0.identifier(.bcp47) } == ["es-ES", "en-US"])
        let others = languages.others.map { $0.identifier(.bcp47) }
        #expect(others.contains("eu") && others.contains("bg"))
        #expect(!others.contains("es") && Set(others).count == others.count)
    }

    // MARK: Screens

    @Test func rendersTheScreens() throws {
        let defaults = try #require(UserDefaults(suiteName: "knode-transcription-\(UUID().uuidString)"))
        Vocabulary.store(["Ada Lovelace", "Knode", "Brightle"], in: defaults)
        let processor = RecordingsProcessor(store: RoutingSpaceStore(), transcriber: DeviceTranscriber(), summarizer: FoundationModelsSummarizer(), spaceURLs: { [] })
        let models = SpeechModelStore(home: KnodeHome(url: try folder()))
        try Screens.render("transcription-settings", width: 640, height: 640) {
            TranscriptionSettingsView(processor: processor, models: models, defaults: defaults)
        }
        try Screens.render("recording-player", width: 640, height: 44) {
            RecordingPlayerBar(player: RecordingPlayer(), copyLink: { _ in })
        }
    }
}

/// Renders a screen in light and dark, through a window so scroll views and text fields draw too.
/// With `KNODE_SCREENS` set to a folder, the images are kept there to look at.
@MainActor
enum Screens {
    static func render<Content: View>(_ name: String, width: CGFloat, height: CGFloat, @ViewBuilder content: () -> Content) throws {
        for (suffix, appearance) in [("light", NSAppearance.Name.aqua), ("dark", .darkAqua)] {
            let view = NSHostingView(rootView: content().frame(width: width, height: height).knodeTheme(background: true))
            view.frame = NSRect(x: 0, y: 0, width: width, height: height)
            let window = NSWindow(contentRect: view.frame, styleMask: [.borderless], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.appearance = NSAppearance(named: appearance)
            window.contentView = view
            view.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.3))
            view.layoutSubtreeIfNeeded()
            let bitmap = try #require(view.bitmapImageRepForCachingDisplay(in: view.bounds))
            view.cacheDisplay(in: view.bounds, to: bitmap)
            let png = try #require(bitmap.representation(using: .png, properties: [:]))
            #expect(png.count > 1000)
            if let folder = ProcessInfo.processInfo.environment["KNODE_SCREENS"] {
                try png.write(to: URL(filePath: folder).appending(path: "\(name)-\(suffix).png"))
            }
            window.close()
        }
    }

    /// The same once what the screen loads has come: it waits without holding the main actor.
    static func renderLoaded<Content: View>(_ name: String, width: CGFloat, height: CGFloat, @ViewBuilder content: () -> Content) async throws {
        let view = NSHostingView(rootView: content().frame(width: width, height: height).knodeTheme(background: true))
        view.frame = NSRect(x: 0, y: 0, width: width, height: height)
        let window = NSWindow(contentRect: view.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: .aqua)
        window.contentView = view
        view.layoutSubtreeIfNeeded()
        try await Task.sleep(for: .milliseconds(500))
        view.layoutSubtreeIfNeeded()
        let bitmap = try #require(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: bitmap)
        let png = try #require(bitmap.representation(using: .png, properties: [:]))
        #expect(png.count > 1000)
        if let folder = ProcessInfo.processInfo.environment["KNODE_SCREENS"] {
            try png.write(to: URL(filePath: folder).appending(path: "\(name).png"))
        }
        window.close()
    }
}
