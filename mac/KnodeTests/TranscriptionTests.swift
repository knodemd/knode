import AppKit
import AVFoundation
import Foundation
import SwiftUI
import Speakers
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

    private func model(_ data: Data, at url: URL, sha256: String? = nil) async throws -> SpeechModel {
        try data.write(to: url)
        let sum = try await SpeechModelStore.sha256(of: url)
        return SpeechModel(files: [SpeechModelFile(path: "one/test.bin", url: url, size: Int64(data.count), sha256: sha256 ?? sum)])
    }

    @Test func theModelIsUsedOnlyOnceItsChecksumIsRight() async throws {
        let folder = try folder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let home = folder.appending(path: "home", directoryHint: .isDirectory)
        let file = try await model(Data(repeating: 7, count: 100_000), at: folder.appending(path: "source"))

        let store = SpeechModelStore(model: file, folder: home, drafts: folder.appending(path: "drafts"))
        #expect(store.state == .missing, "Nothing is downloaded until the person asks.")
        store.download()
        #expect(store.isBusy)
        await store.wait()
        #expect(store.state == .ready)
        #expect(SpeechModelStore(model: file, folder: home).state == .ready, "It is found again.")
        try store.remove()
        #expect(store.state == .missing && !FileManager.default.fileExists(atPath: home.appending(path: "one/test.bin").path))

        var wrong = file
        wrong.files[0].sha256 = String(repeating: "0", count: 64)
        let refused = SpeechModelStore(model: wrong, folder: home)
        refused.download()
        await refused.wait()
        #expect(refused.state == .failed(SpeechModelError.wrongFile.localizedDescription))
        let left = try FileManager.default.contentsOfDirectory(atPath: home.appending(path: "one").path)
        #expect(left.isEmpty, "Neither the model nor the partial download is kept.")
    }

    // MARK: Whisper's audio

    @Test func tellingVoicesApartNeedsOnlyTheSmallModels() throws {
        #expect(SpeechModel.voices.size < 25_000_000)
        #expect(SpeechModel.voicesRevision == VoiceSeparation.revision, "FluidAudio refuses the models of another version.")
    }

    @Test func theModelsSayTheirVersionToTheLibrary() async throws {
        let folder = try folder()
        defer { try? FileManager.default.removeItem(at: folder) }
        try FileManager.default.createDirectory(at: folder.appending(path: "speaker-diarization"), withIntermediateDirectories: true)
        // Without the models it fails, after saying which version they are.
        await #expect(throws: (any Error).self) {
            _ = try await VoiceSeparation.turns(of: folder.appending(path: "none.wav"), models: folder, revision: SpeechModel.voicesRevision)
        }
        let said = try String(contentsOf: folder.appending(path: VoiceSeparation.revisionFile), encoding: .utf8)
        #expect(said.trimmingCharacters(in: .whitespacesAndNewlines) == VoiceSeparation.revision)
    }

    @Test func eachSetOfModelsComesAndGoesOnItsOwn() async throws {
        let folder = try folder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let home = folder.appending(path: "home", directoryHint: .isDirectory)
        var small = try await model(Data(repeating: 1, count: 1000), at: folder.appending(path: "small"))
        small.files[0].path = "voices/small.bin"
        let large = try await model(Data(repeating: 2, count: 2000), at: folder.appending(path: "large"))
        let voices = SpeechModelStore(model: small, folder: home, drafts: folder.appending(path: "drafts"))
        let store = SpeechModelStore(model: large, folder: home, drafts: folder.appending(path: "drafts"), voices: voices)
        store.download()
        await store.wait()
        #expect(store.state == .ready && voices.state == .missing, "Who did not ask for the voices does not get them.")
        voices.download()
        await voices.wait()
        try store.remove()
        #expect(store.state == .missing && voices.state == .ready)
        #expect(small.missing(in: home).isEmpty)
    }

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
        #expect(SampleReader.cut(samples, SpeechSpan(start: 0.5, end: 1.5)).count == 16_000)
        #expect(SampleReader.cut(samples, SpeechSpan(start: 2.9, end: 9)).count == samples.count - 46_400)
        #expect((16_000...32_000).contains(SampleReader.quietMoment(in: samples)))
    }

    // MARK: Pieces, echo and voices

    @Test func aRecordingIsCutWhereNobodyTalks() {
        let speech = [(0.5, 9.0), (9.4, 18.0), (18.2, 29.0), (31.0, 32.0), (90.0, 91.0)].map { SpeechSpan(start: $0.0, end: $0.1) }
        let pieces = SpeechPieces.make(speech, duration: 91.05)
        #expect(pieces.count == 4, "Two that fit together, one too long to join, and two after a pause.")
        #expect(pieces.allSatisfy { $0.length <= SpeechPieces.longest + 2 * SpeechPieces.margin })
        #expect(abs(pieces[0].start - 0.3) < 0.001 && abs(pieces[0].end - 18.1) < 0.001, "The margin stops halfway to the next piece.")
        #expect(pieces.last?.end == 91.05)
        #expect(SpeechPieces.make([], duration: 10).isEmpty)
    }

    @Test func aTranscriptCutShortGoesOnWhereItWas() throws {
        let folder = try folder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let audio = folder.appending(path: "meeting.m4a"), drafts = folder.appending(path: "drafts")
        try Data(repeating: 7, count: 5000).write(to: audio)
        var draft = SpeechDraft(of: audio, recipe: ["es"], in: drafts)
        #expect(draft[1200] == nil)
        draft.keep(words("Hola a todos", from: 1200), at: 1200)
        draft.keep([], at: 9000)

        let again = SpeechDraft(of: audio, recipe: ["es"], in: drafts)
        #expect(again[1200]?.map(\.text) == [" Hola", " a", " todos"])
        #expect(again[9000]?.isEmpty == true, "Nothing was said there, which is known too.")
        #expect(SpeechDraft(of: audio, recipe: ["en"], in: drafts)[1200] == nil, "Another language is another transcript.")

        SpeechDraft.clean(drafts)
        #expect(SpeechDraft(of: audio, recipe: ["es"], in: drafts)[1200] != nil)
        SpeechDraft.clean(drafts, now: .now + SpeechDraft.kept + 60)
        #expect(SpeechDraft(of: audio, recipe: ["es"], in: drafts)[1200] == nil, "Nobody came back to it.")
        draft.keep([], at: 9000)
        draft.remove()
        #expect(try FileManager.default.contentsOfDirectory(atPath: drafts.path).isEmpty)
    }

    private func said(_ text: String, _ start: Int, _ speaker: String) -> TranscriptSegment {
        TranscriptSegment(startMs: start, endMs: start + 3000, speaker: speaker, text: text)
    }

    @Test func whatTheMicrophoneHeardOfTheSpeakersIsLeftOut() {
        let others = [said("Entonces, ¿cuándo llegan las sillas del jardín?", 9000, "Others"), said("Sí, claro.", 14_000, "Others")]
        let own = [
            said("cuándo llegan las sillas del jardí", 9800, "Me"),
            said("Sí, claro.", 14_500, "Me"),
            said("Las mesas ya están pintadas de verde.", 13_000, "Me"),
            said("Entonces, ¿cuándo llegan las sillas del jardín?", 60_000, "Me"),
        ]
        #expect(Echo.removed(from: own, heardIn: others) == Array(own[1...]), "Said again a minute later, it is the person.")
        #expect(Echo.removed(from: own, heardIn: []) == own)
    }

    @Test func aReplyDuringALongSentenceIsNoEcho() {
        let long = TranscriptSegment(startMs: 0, endMs: 27_000, speaker: "Others", text: """
        Bueno, yo creo que lo que hay que hacer es pintar la valla antes de que llegue el invierno, pero no sé si \
        nos va a dar tiempo, porque la madera no está seca y el tipo que lo hacía no contesta, así que o lo hacemos \
        nosotros este sábado, que es cuando podemos, o lo dejamos para la primavera y ya está, que tampoco es un problema.
        """)
        let replies = ["Yo creo que no", "Pero no lo podemos hacer", "No, no es un problema", "Que sí, que lo hacemos", "Es que no hay tiempo"]
        for (index, reply) in replies.enumerated() {
            for start in stride(from: 1000 + index * 300, to: 26_000, by: 2500) {
                let own = said(reply, start, "Me")
                #expect(Echo.removed(from: [own], heardIn: [long]) == [own], "\(reply) at \(start)")
            }
        }
        // The speakers of the Mac, heard at the moment they said it.
        #expect(Echo.removed(from: [said("pintar la valla antes de que llegue el invierno", 4500, "Me")], heardIn: [long]).isEmpty)
    }

    private func words(_ text: String, from start: Int, each: Int = 300) -> [HeardWord] {
        text.split(separator: " ").enumerated().map { HeardWord(text: " \($1)", startMs: start + $0 * each, endMs: start + ($0 + 1) * each) }
    }

    @Test func eachVoiceGetsItsWords() {
        let turns = [VoiceTurn(voice: "b", startMs: 0, endMs: 6000), VoiceTurn(voice: "a", startMs: 6000, endMs: 12_000), VoiceTurn(voice: "cough", startMs: 3000, endMs: 3200)]
        let sentences = [
            words("One two three four five", from: 0),
            // Changes halfway, and one word a little late.
            words("six seven eight nine ten eleven twelve thirteen", from: 4900),
        ]
        let named = Voices.named(sentences, turns: turns, as: "Others")
        #expect(named.map(\.speaker) == ["Speaker 1", "Speaker 1", "Speaker 2"], "In the order they talk, without the cough.")
        #expect(named.map(\.text) == ["One two three four five", "six seven eight nine", "ten eleven twelve thirteen"])
        #expect(Voices.named(sentences, turns: [turns[0]], as: "Others").allSatisfy { $0.speaker == "Others" }, "One voice needs no number.")
        #expect(Voices.named(sentences, turns: [], as: nil).map(\.speaker) == [nil, nil])
    }

    @Test func theTracksStayInStepWhenOneLosesSound() throws {
        let folder = try folder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let url = folder.appending(path: "microphone.m4a")
        let writer = try TrackWriter(role: .microphone, url: url)
        let format = AVAudioFormat(standardFormatWithSampleRate: 16_000, channels: 1)!
        let second = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 16_000)!
        second.frameLength = 16_000
        writer.append(second, at: 0.44)
        writer.append(second, at: 1.46)
        // Five seconds without a microphone, while the headphones connect.
        writer.append(second, at: 7.44)
        try writer.finish()
        let file = try AVAudioFile(forReading: url)
        #expect(abs(Double(file.length) / file.processingFormat.sampleRate - 8.44) < 0.1)
    }

    @Test func aPauseTakesNoTime() {
        let timeline = RecordingTimeline()
        func host(_ seconds: Double) -> UInt64 { AVAudioTime.hostTime(forSeconds: seconds) }
        #expect(timeline.position(host(100)) == 0)
        #expect(abs(timeline.position(host(103)) - 3) < 0.001)
        timeline.pause(at: host(105))
        timeline.pause(at: host(110))
        timeline.resume(at: host(125))
        #expect(abs(timeline.position(host(126)) - 6) < 0.001)
    }

    // MARK: Languages

    @Test func aLanguageNobodyKnowsHereAsksForTheModel() async throws {
        let transcriber = DeviceTranscriber(words: { [] }, preferredLanguages: { ["en-US"] }, models: { nil })
        await #expect(throws: TranscriptionError.needsModel("Basque")) {
            _ = try await transcriber.transcribe([], locale: Locale(identifier: "eu"), progress: { _ in })
        }
        await #expect(throws: TranscriptionError.unsupportedLocale("ie")) {
            _ = try await transcriber.transcribe([], locale: Locale(identifier: "ie"), progress: { _ in })
        }
    }

    @Test func theLanguageIsTheOneHeardMostInThePersonsOwnForm() {
        let own = ["en-GB", "es-ES"]
        func language(_ votes: [String: Double]) -> String { WhisperTranscriber.language(votes, preferred: own).identifier(.bcp47) }
        #expect(language(["es": 60, "en": 3]) == "es-ES")
        #expect(language(["gl": 12, "es": 9]) == "es-ES", "A close language the person does not speak is most likely theirs.")
        #expect(language(["ca": 40, "es": 4]) == "ca")
        #expect(language([:]) == "en-GB")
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
        let processor = RecordingsProcessor(store: RoutingSpaceStore(), transcriber: DeviceTranscriber(models: { nil }), summarizer: FoundationModelsSummarizer(), spaceURLs: { [] })
        let models = SpeechModelStore(folder: try folder(), voices: SpeechModelStore(model: .voices, folder: try folder()))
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
    /// How the app looks in the pictures, whatever the person of this Mac chose:
    /// `KNODE_SCREENS_COLORS=ink` draws them in ink and paper.
    static let looks: UserDefaults = {
        let defaults = UserDefaults(suiteName: "md.knode.screens") ?? .standard
        defaults.set(ProcessInfo.processInfo.environment["KNODE_SCREENS_COLORS"], forKey: KColors.key)
        return defaults
    }()

    static func render<Content: View>(_ name: String, width: CGFloat, height: CGFloat, @ViewBuilder content: () -> Content) throws {
        for (suffix, appearance) in [("light", NSAppearance.Name.aqua), ("dark", .darkAqua)] {
            let view = NSHostingView(rootView: content().frame(width: width, height: height).knodeTheme(background: true).defaultAppStorage(looks))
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
        let view = NSHostingView(rootView: content().frame(width: width, height: height).knodeTheme(background: true).defaultAppStorage(looks))
        view.frame = NSRect(x: 0, y: 0, width: width, height: height)
        let window = NSWindow(contentRect: view.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        // `KNODE_SCREENS_DARK=1` draws them in the dark.
        window.appearance = NSAppearance(named: ProcessInfo.processInfo.environment["KNODE_SCREENS_DARK"] == nil ? .aqua : .darkAqua)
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
