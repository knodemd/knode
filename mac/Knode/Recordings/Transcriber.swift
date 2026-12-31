import AVFoundation
import CoreMedia
import Foundation
import NaturalLanguage
import Speakers
import Speech
import UniformTypeIdentifiers

/// Why a recording could not be transcribed.
enum TranscriptionError: Error, LocalizedError, Equatable {
    case unavailable
    case unsupportedLocale(String)
    case assetsUnavailable(String)
    case unreadableAudio(String)
    /// Apple's recognition does not know the language, and the model that does is not on this Mac.
    case needsModel(String)

    var errorDescription: String? {
        switch self {
        case .unavailable:
            String(localized: "Speech recognition on the device is not available on this Mac.")
        case .unsupportedLocale(let locale):
            String(localized: "Transcription on the device does not support \(locale).")
        case .assetsUnavailable(let reason):
            String(localized: "The speech model for this language could not be installed: \(reason).")
        case .unreadableAudio(let reason):
            String(localized: "The audio could not be read: \(reason).")
        case .needsModel(let language):
            String(localized: "Apple's speech recognition does not know \(language). Download the transcription models in Settings > Recordings, then retry.")
        }
    }
}

/// Turns the tracks of a recording into one transcript, on the device.
protocol Transcriber: Sendable {
    /// Transcribes every track and merges them in time order. `progress` goes from 0 to 1 over all
    /// tracks. Cancelling the task stops it with `CancellationError`.
    func transcribe(
        _ tracks: [RecordedTrack],
        locale: Locale?,
        progress: @escaping @Sendable (Double) -> Void
    ) async throws -> Transcript
}

/// Transcribes each track on its own and merges the segments, labelled by track.
protocol TrackTranscriber: Sendable {
    /// The locale to use: `preferred` when supported, else the best match of the user's languages.
    func resolveLocale(_ preferred: Locale?) async throws -> Locale
    /// The segments of one file, without speakers, in time order.
    func segments(of url: URL, locale: Locale, progress: @escaping @Sendable (Double) -> Void) async throws -> [TranscriptSegment]
    /// The supported locales of the user's languages, one per language, in the user's order: the
    /// languages a recording without a language may be in.
    func candidateLocales() async throws -> [Locale]
    /// A short clip of the file to hear which language is spoken, removed by the caller; `nil` when
    /// none can be cut.
    func languageSample(of url: URL) async throws -> URL?
    /// The region the person lives in, such as `ES`.
    var region: String? { get }
}

extension TrackTranscriber {
    func transcribe(
        _ tracks: [RecordedTrack],
        locale: Locale?,
        progress: @escaping @Sendable (Double) -> Void
    ) async throws -> Transcript {
        let resolved = if let locale { try await resolveLocale(locale) } else { try await detectLocale(tracks) }
        var perTrack: [(RecordedTrack, [TranscriptSegment])] = []
        for (index, track) in tracks.enumerated() {
            try Task.checkCancellation()
            let share = 1 / Double(max(tracks.count, 1))
            let segments = try await segments(of: track.url, locale: resolved) { value in
                progress((Double(index) + min(max(value, 0), 1)) * share)
            }
            perTrack.append((track, segments))
        }
        progress(1)
        return Transcript(locale: resolved.identifier(.bcp47), segments: TranscriptMerger.merge(perTrack))
    }

    func candidateLocales() async throws -> [Locale] { [try await resolveLocale(nil)] }

    func languageSample(of url: URL) async throws -> URL? { nil }

    var region: String? { Locale.current.region?.identifier }

    /// The language spoken, for a recording that has none: a clip of each track is transcribed in each
    /// of the user's languages and the one whose words read most like that language wins. The
    /// language of their region is tried too, and others when none reads like its own: a person in Spain whose Mac is in English alone and who
    /// speaks Spanish gets a Spanish transcript, not Spanish written with English words.
    func detectLocale(_ tracks: [RecordedTrack]) async throws -> Locale {
        let candidates = try await candidateLocales()
        guard !candidates.isEmpty else { return try await resolveLocale(nil) }
        // Every track: a person who listens leaves a microphone with nothing to go by.
        var clips: [URL] = []
        defer { for clip in clips { try? FileManager.default.removeItem(at: clip) } }
        for track in tracks {
            if let clip = try await languageSample(of: track.url) { clips.append(clip) }
        }
        guard !clips.isEmpty else { return candidates[0] }
        var heard: [(Locale, String)] = []
        func listen(in candidate: Locale) async throws -> String {
            var text: [String] = []
            for clip in clips {
                try Task.checkCancellation()
                text += try await segments(of: clip, locale: candidate) { _ in }.map(\.text)
            }
            return text.joined(separator: " ")
        }
        for candidate in candidates { heard.append((candidate, try await listen(in: candidate))) }
        for language in TranscriptionLocale.others(than: heard, region: region) {
            // It may not be known here, or its model may not come: the person's own still stand.
            do {
                let other = try await resolveLocale(Locale(identifier: language))
                let text = try await listen(in: other)
                if TranscriptionLocale.isEnough(text, beside: heard) { heard.append((other, text)) }
            } catch { try Task.checkCancellation() }
        }
        return TranscriptionLocale.mostLikely(heard) ?? candidates[0]
    }
}

/// Merging the segments of several tracks into one transcript.
enum TranscriptMerger {
    /// Gives each track's segments its speaker (`Me`, `Others`, or none in a room) and sorts them all
    /// by start time; on a tie the microphone comes first. Nothing is dropped.
    static func merge(_ tracks: [(RecordedTrack, [TranscriptSegment])]) -> [TranscriptSegment] {
        let order: [RecordedTrack.Role: Int] = [.microphone: 0, .mixed: 0, .system: 1]
        var labelled: [(segment: TranscriptSegment, order: Int, index: Int)] = []
        for (track, segments) in tracks {
            for (index, segment) in segments.enumerated() {
                var segment = segment
                segment.speaker = track.speaker ?? segment.speaker
                labelled.append((segment, order[track.role] ?? 0, index))
            }
        }
        return labelled.sorted { lhs, rhs in
            if lhs.segment.startMs != rhs.segment.startMs { return lhs.segment.startMs < rhs.segment.startMs }
            if lhs.order != rhs.order { return lhs.order < rhs.order }
            return lhs.index < rhs.index
        }
        .map(\.segment)
    }
}

/// Choosing the transcription language.
enum TranscriptionLocale {
    /// The first of the user's preferred languages that is supported, matched by language and
    /// region, then by language alone; `nil` when none is.
    static func bestMatch(preferred: [String], supported: [Locale]) -> Locale? {
        for identifier in preferred {
            let wanted = Locale(identifier: identifier)
            if let exact = supported.first(where: { $0.identifier(.bcp47) == wanted.identifier(.bcp47) }) { return exact }
            guard let language = wanted.language.languageCode?.identifier else { continue }
            let sameLanguage = supported.filter { $0.language.languageCode?.identifier == language }
            if let region = wanted.region?.identifier,
               let sameRegion = sameLanguage.first(where: { $0.region?.identifier == region }) {
                return sameRegion
            }
            // The language's usual region (en-US for English, es-ES for Spanish), else the first.
            let usual = Locale(identifier: Locale.Language(identifier: language).maximalIdentifier).region?.identifier
            if let usual, let match = sameLanguage.first(where: { $0.region?.identifier == usual }) { return match }
            if let first = sameLanguage.sorted(by: { $0.identifier(.bcp47) < $1.identifier(.bcp47) }).first {
                return first
            }
        }
        return nil
    }

    /// Of the user's languages, one supported locale per language, in the user's order.
    static func candidates(preferred: [String], supported: [Locale]) -> [Locale] {
        var seen: Set<String> = []
        return preferred.compactMap { identifier in
            guard let match = bestMatch(preferred: [identifier], supported: supported),
                  let language = match.language.languageCode?.identifier,
                  seen.insert(language).inserted
            else { return nil }
            return match
        }
    }

    /// The languages to try besides those it was transcribed in. The one of the region the person lives
    /// in, always: English recognition can write a Spanish meeting in words that pass for English. And
    /// those the text looks like, when it reads like none of the ones it was transcribed in. None when
    /// one of the person's languages cannot be told from its text, such as Cantonese: any other would
    /// seem better.
    static func others(than heard: [(Locale, String)], region: String?) -> [String] {
        let known = Set(heard.compactMap { code(of: $0.0) })
        guard known.isSubset(of: tellable), heard.contains(where: { words(in: $0.1) > 0 }) else { return [] }
        var found: [String: Double] = [:]
        for (_, text) in heard {
            for (code, probability) in reading(text) where !known.contains(code) && probability >= 0.15 {
                found[code] = max(found[code] ?? 0, probability)
            }
        }
        let local = region.flatMap { code(of: Locale(identifier: Locale.Language(identifier: "und-\($0)").maximalIdentifier)) }
        let looks = heard.contains { readsWell($0.1, in: $0.0) } ? [] : found.sorted { ($0.value, $1.key) > ($1.value, $0.key) }.map(\.key)
        var seen = known
        return Array(([local].compactMap { $0 } + looks).filter { tellable.contains($0) && seen.insert($0).inserted }.prefix(2))
    }

    /// Whether a language the person did not list heard enough to be the one spoken. The recognition of
    /// the wrong language writes fewer words. Beside one of theirs that reads well it takes half as many
    /// again: a close call is theirs.
    static func isEnough(_ text: String, beside heard: [(Locale, String)]) -> Bool {
        let said = Double(words(in: text))
        return heard.allSatisfy { said >= Double(words(in: $0.1)) * (readsWell($0.1, in: $0.0) ? 1.5 : 0.5) }
    }

    /// Of the same clip transcribed in each locale, the locale whose text reads most like its own
    /// language; `nil` when no text says anything.
    static func mostLikely(_ heard: [(Locale, String)]) -> Locale? {
        var best: (locale: Locale, score: Double)?
        for (locale, text) in heard {
            guard let code = code(of: locale) else { continue }
            // A wrong model hears few, short words; the right one more of them.
            let score = (reading(text)[code] ?? 0) * log(Double(words(in: text)) + 1)
            if score > (best?.score ?? 0) { best = (locale, score) }
        }
        return best?.locale
    }

    private static func readsWell(_ text: String, in locale: Locale) -> Bool {
        code(of: locale).flatMap { reading(text)[$0] } ?? 0 >= 0.5
    }

    /// The languages a text reads like, by code: Chinese is one, in either script.
    private static func reading(_ text: String) -> [String: Double] {
        let recognizer = NLLanguageRecognizer()
        recognizer.processString(text)
        return recognizer.languageHypotheses(withMaximum: 5).reduce(into: [:]) { found, guess in
            if let code = code(of: Locale(identifier: guess.key.rawValue)) { found[code, default: 0] += guess.value }
        }
    }

    private static func code(of locale: Locale) -> String? { locale.language.languageCode?.identifier }

    /// The languages `NLLanguageRecognizer` can tell.
    private static let tellable: Set<String> = [
        "am", "ar", "bg", "bn", "bo", "ca", "cs", "da", "de", "el", "en", "es", "fa", "fi", "fr", "gu", "he", "hi",
        "hr", "hu", "hy", "id", "is", "it", "ja", "ka", "kk", "km", "kn", "ko", "lo", "ml", "mn", "mr", "ms", "my",
        "nb", "nl", "or", "pa", "pl", "pt", "ro", "ru", "si", "sk", "sv", "ta", "te", "th", "tr", "uk", "ur", "vi", "zh",
    ]

    /// Counted as each language does: Chinese, Japanese and Thai put no spaces between words.
    private static func words(in text: String) -> Int {
        let tokenizer = NLTokenizer(unit: .word)
        tokenizer.string = text
        return tokenizer.tokens(for: text.startIndex..<text.endIndex).count
    }
}

/// Transcription with `SpeechAnalyzer` (macOS 26), which runs on the device and installs the
/// language's model through `AssetInventory` the first time. `SpeechTranscriber` reads long
/// recordings best but knows few languages and ignores the person's own words;
/// `DictationTranscriber` knows many more languages and listens for those words. So a language the
/// first does not know goes to the second, and when the person listed words both listen, and the
/// words the second heard are put into the text of the first (`Vocabulary`).
struct SpeechAnalyzerTranscriber: Transcriber, TrackTranscriber {
    var preferredLanguages: @Sendable () -> [String] = { Locale.preferredLanguages }
    /// Names and jargon to listen for.
    var words: @Sendable () -> [String] = { [] }
    var region: String? = Locale.current.region?.identifier
    /// The folder with the models that tell voices apart, or `nil` to keep one name for each track.
    var voices: URL?
    /// Where audio the speech analyzer cannot read as it is gets decoded first.
    var scratch: URL = FileManager.default.temporaryDirectory.appending(path: "Knode Decoding", directoryHint: .isDirectory)

    /// Every locale Apple's recognition knows on this Mac, those of `SpeechTranscriber` first.
    static func supportedLocales() async -> [Locale] {
        let speech = SpeechTranscriber.isAvailable ? await SpeechTranscriber.supportedLocales : []
        let languages = Set(speech.compactMap { $0.language.languageCode?.identifier })
        return speech + (await DictationTranscriber.supportedLocales).filter { locale in
            !languages.contains(locale.language.languageCode?.identifier ?? "")
        }
    }

    func resolveLocale(_ preferred: Locale?) async throws -> Locale {
        let supported = await Self.supportedLocales()
        guard !supported.isEmpty else { throw TranscriptionError.unavailable }
        if let preferred {
            guard let match = TranscriptionLocale.bestMatch(preferred: [preferred.identifier(.bcp47)], supported: supported) else {
                throw TranscriptionError.unsupportedLocale(preferred.identifier(.bcp47))
            }
            return match
        }
        if let match = TranscriptionLocale.bestMatch(preferred: preferredLanguages(), supported: supported) {
            return match
        }
        if let english = supported.first(where: { $0.identifier(.bcp47) == "en-US" }) { return english }
        throw TranscriptionError.unsupportedLocale(preferredLanguages().first ?? Locale.current.identifier(.bcp47))
    }

    func candidateLocales() async throws -> [Locale] {
        let found = TranscriptionLocale.candidates(preferred: preferredLanguages(), supported: await Self.supportedLocales())
        return found.isEmpty ? [try await resolveLocale(nil)] : Array(found.prefix(3))
    }

    /// Ninety seconds from the middle of the file, where people are most likely talking.
    func languageSample(of url: URL) async throws -> URL? {
        let opened = try await AudioReading.open(url, scratch: scratch)
        defer { opened.removeTemporary() }
        let file = opened.file
        let rate = file.processingFormat.sampleRate
        let length = AVAudioFramePosition(90 * rate)
        guard file.length > 0, rate > 0 else { return nil }
        let start = max(0, file.length / 2 - length / 2)
        let count = AVAudioFrameCount(min(length, file.length - start))
        guard let buffer = AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: count) else { return nil }
        file.framePosition = start
        try file.read(into: buffer, frameCount: count)
        try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let clip = scratch.appending(path: "\(UUID().uuidString)-sample.caf")
        do {
            let output = try AVAudioFile(forWriting: clip, settings: file.processingFormat.settings, commonFormat: file.processingFormat.commonFormat, interleaved: file.processingFormat.isInterleaved)
            try output.write(from: buffer)
        } catch {
            try? FileManager.default.removeItem(at: clip)
            throw TranscriptionError.unreadableAudio(error.localizedDescription)
        }
        return clip
    }

    func transcribe(_ tracks: [RecordedTrack], locale: Locale?, progress: @escaping @Sendable (Double) -> Void) async throws -> Transcript {
        let resolved = if let locale { try await resolveLocale(locale) } else { try await detectLocale(tracks) }
        var own: [TranscriptSegment] = [], others: [TranscriptSegment] = []
        for (index, track) in tracks.enumerated() {
            try Task.checkCancellation()
            let share = 1 / Double(max(tracks.count, 1))
            let sentences = try await sentences(of: track.url, locale: resolved) { value in
                progress((Double(index) + 0.9 * min(max(value, 0), 1)) * share)
            }
            if track.role == .microphone {
                own += Voices.named(sentences, turns: [], as: track.speaker)
            } else {
                var turns: [VoiceTurn] = []
                if voices != nil, !sentences.isEmpty {
                    let opened = try await AudioReading.open(track.url, scratch: scratch)
                    defer { opened.removeTemporary() }
                    turns = try await Voices.turns(of: opened.file.url, models: voices)
                }
                others += Voices.named(sentences, turns: turns, as: track.speaker)
            }
        }
        progress(1)
        return Transcript(locale: resolved.identifier(.bcp47), segments: Voices.together(own: own, others: others))
    }

    func segments(of url: URL, locale: Locale, progress: @escaping @Sendable (Double) -> Void) async throws -> [TranscriptSegment] {
        Voices.named(try await sentences(of: url, locale: locale, progress: progress), turns: [], as: nil)
    }

    /// The words of a file, a sentence at a time, in time order.
    private func sentences(of url: URL, locale: Locale, progress: @escaping @Sendable (Double) -> Void) async throws -> [[HeardWord]] {
        let words = Array(words().prefix(Vocabulary.limit))
        let identifier = locale.identifier(.bcp47)
        let speechKnows = SpeechTranscriber.isAvailable
            ? await SpeechTranscriber.supportedLocales.contains { $0.identifier(.bcp47) == identifier } : false
        let dictationKnows = await DictationTranscriber.supportedLocales.contains { $0.identifier(.bcp47) == identifier }
        let speech = speechKnows
            ? SpeechTranscriber(locale: locale, transcriptionOptions: [], reportingOptions: [], attributeOptions: [.audioTimeRange]) : nil
        let dictation = dictationKnows && (speech == nil || !words.isEmpty)
            ? DictationTranscriber(locale: locale, contentHints: [], transcriptionOptions: [.punctuation], reportingOptions: [], attributeOptions: [.audioTimeRange]) : nil
        let modules: [any SpeechModule] = [speech as (any SpeechModule)?, dictation].compactMap { $0 }
        guard !modules.isEmpty else { throw TranscriptionError.unsupportedLocale(identifier) }
        try await Self.installAssets(for: modules)

        let opened = try await AudioReading.open(url, scratch: scratch)
        defer { opened.removeTemporary() }
        let file = opened.file
        let total = Double(file.length) / file.processingFormat.sampleRate
        guard total > 0 else { return [] }

        let analyzer = SpeechAnalyzer(modules: modules)
        if !words.isEmpty {
            let context = AnalysisContext()
            context.contextualStrings[.general] = words
            try await analyzer.setContext(context)
        }
        let report: @Sendable ([HeardWord]) -> Void = { heard in
            if let end = heard.last?.endMs { progress(min(Double(end) / 1000 / total, 0.99)) }
        }
        // The first engine there is reports the progress; both see the same audio.
        let dictationReports = speech == nil
        let spoken = Task {
            var heard: [[HeardWord]] = []
            guard let speech else { return heard }
            for try await result in speech.results {
                heard.append(Self.words(of: result.text, range: result.range))
                report(heard.last ?? [])
            }
            return heard
        }
        let dictated = Task {
            var heard: [[HeardWord]] = []
            guard let dictation else { return heard }
            for try await result in dictation.results {
                heard.append(Self.words(of: result.text, range: result.range))
                if dictationReports { report(heard.last ?? []) }
            }
            return heard
        }
        do {
            try await withTaskCancellationHandler {
                try await analyzer.start(inputAudioFile: file, finishAfterFile: true)
                _ = try await spoken.value
                _ = try await dictated.value
            } onCancel: {
                spoken.cancel()
                dictated.cancel()
                Task { await analyzer.cancelAndFinishNow() }
            }
        } catch {
            spoken.cancel()
            dictated.cancel()
            await analyzer.cancelAndFinishNow()
            throw Task.isCancelled ? CancellationError() : error
        }
        try Task.checkCancellation()
        progress(1)
        let extra = try await dictated.value
        guard speech != nil else { return Self.sentences(extra) }
        let listener = Vocabulary.heard(words, in: extra.flatMap { $0 })
        return Self.sentences(try await spoken.value.map { Vocabulary.correct($0, with: listener) })
    }

    private static func sentences(_ results: [[HeardWord]]) -> [[HeardWord]] {
        results.flatMap(HeardWord.grouped).sorted { ($0.first?.startMs ?? 0) < ($1.first?.startMs ?? 0) }
    }

    /// The words of a result with their times; one without a time of its own takes the result's.
    private static func words(of text: AttributedString, range: CMTimeRange) -> [HeardWord] {
        text.runs.map { run in
            let time = run.audioTimeRange ?? range
            let start = milliseconds(time.start)
            return HeardWord(text: String(text[run.range].characters), startMs: start, endMs: max(milliseconds(time.end), start))
        }
    }

    private static func milliseconds(_ time: CMTime) -> Int {
        guard time.isNumeric else { return 0 }
        return Int((time.seconds * 1000).rounded())
    }

    private static func installAssets(for modules: [any SpeechModule]) async throws {
        do {
            if let request = try await AssetInventory.assetInstallationRequest(supporting: modules) {
                try await request.downloadAndInstall()
            }
        } catch {
            throw TranscriptionError.assetsUnavailable(error.localizedDescription)
        }
    }
}

/// Opening a recording's audio for the speech analyzer, which reads an `AVAudioFile`.
enum AudioReading {
    struct Opened {
        var file: AVAudioFile
        /// The decoded copy it reads, when the original could not be read as it is.
        var temporary: URL?

        func removeTemporary() {
            if let temporary { try? FileManager.default.removeItem(at: temporary) }
        }
    }

    /// The file as it is; or, when `AVAudioFile` cannot open it (a QuickTime `.qta` voice memo,
    /// say), a copy decoded through `AVAssetReader` into `scratch`, which the caller removes
    /// with `removeTemporary()`.
    static func open(_ url: URL, scratch: URL) async throws -> Opened {
        // A video is always decoded: its audio track is read through `AVAssetReader`.
        if !isVideo(url), let file = try? AVAudioFile(forReading: url) { return Opened(file: file) }
        let decoded = try await decode(url, into: scratch)
        do {
            return Opened(file: try AVAudioFile(forReading: decoded), temporary: decoded)
        } catch {
            try? FileManager.default.removeItem(at: decoded)
            throw TranscriptionError.unreadableAudio(error.localizedDescription)
        }
    }

    /// Whether the file is a video by its name, such as a `.mov` or `.mp4` added to a space.
    static func isVideo(_ url: URL) -> Bool {
        UTType(filenameExtension: url.pathExtension)?.conforms(to: .movie) ?? false
    }

    /// Decodes the first audio track of any file AVFoundation can read into a 48 kHz mono CAF in
    /// `folder`. The asset reader goes by the file's extension, so a file it does not recognise
    /// is tried again as a QuickTime movie.
    static func decode(_ url: URL, into folder: URL) async throws -> URL {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let output = folder.appending(path: "\(UUID().uuidString).caf")
        do {
            try await read(url, to: output)
        } catch {
            try? FileManager.default.removeItem(at: output)
            let link = folder.appending(path: "\(UUID().uuidString).mov")
            defer { try? FileManager.default.removeItem(at: link) }
            do {
                try FileManager.default.createSymbolicLink(at: link, withDestinationURL: url.resolvingSymlinksInPath())
                try await read(link, to: output)
            } catch {
                try? FileManager.default.removeItem(at: output)
                throw TranscriptionError.unreadableAudio(error.localizedDescription)
            }
        }
        return output
    }

    private static func read(_ url: URL, to output: URL) async throws {
        let asset = AVURLAsset(url: url)
        guard let track = try await asset.loadTracks(withMediaType: .audio).first else {
            throw TranscriptionError.unreadableAudio(String(localized: "the file has no audio"))
        }
        let format = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 48_000, channels: 1, interleaved: false)!
        let reader = try AVAssetReader(asset: asset)
        let trackOutput = AVAssetReaderTrackOutput(track: track, outputSettings: [
            AVFormatIDKey: kAudioFormatLinearPCM,
            AVSampleRateKey: format.sampleRate,
            AVNumberOfChannelsKey: 1,
            AVLinearPCMBitDepthKey: 32,
            AVLinearPCMIsFloatKey: true,
            AVLinearPCMIsBigEndianKey: false,
            AVLinearPCMIsNonInterleaved: false,
        ])
        guard reader.canAdd(trackOutput) else { throw TranscriptionError.unreadableAudio(String(localized: "the audio cannot be decoded")) }
        reader.add(trackOutput)
        guard reader.startReading() else {
            throw TranscriptionError.unreadableAudio(reader.error?.localizedDescription ?? String(localized: "the audio cannot be decoded"))
        }
        let file = try AVAudioFile(forWriting: output, settings: format.settings, commonFormat: .pcmFormatFloat32, interleaved: false)
        defer { file.close() }
        while let sample = trackOutput.copyNextSampleBuffer() {
            try Task.checkCancellation()
            let frames = CMSampleBufferGetNumSamples(sample)
            guard frames > 0, let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frames)) else { continue }
            buffer.frameLength = AVAudioFrameCount(frames)
            let status = CMSampleBufferCopyPCMDataIntoAudioBufferList(sample, at: 0, frameCount: Int32(frames), into: buffer.mutableAudioBufferList)
            guard status == noErr else { throw TranscriptionError.unreadableAudio(String(localized: "Core Media error \(String(status))")) }
            try file.write(from: buffer)
        }
        if reader.status == .failed {
            throw TranscriptionError.unreadableAudio(reader.error?.localizedDescription ?? String(localized: "the audio cannot be decoded"))
        }
    }
}
