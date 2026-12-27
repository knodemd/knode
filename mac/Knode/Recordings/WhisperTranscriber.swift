import AVFoundation
import Foundation
import Speakers
import Synchronization
import whisper

/// Transcription with Whisper and models on this device. It finds the moments when someone talks,
/// hears which language it is, writes each moment on its own, leaves out what the microphone heard of
/// the speakers, and tells the voices apart.
struct WhisperTranscriber: Transcriber {
    let engine: WhisperEngine
    /// The folder with the models that tell voices apart, or `nil` to keep one name for each track.
    var voices: URL?
    /// Names and jargon to listen for.
    var words: [String] = []
    /// The languages the person speaks, for a recording that does not say its own.
    var preferredLanguages: [String] = Locale.preferredLanguages
    var scratch: URL = FileManager.default.temporaryDirectory.appending(path: "Knode Decoding", directoryHint: .isDirectory)
    /// Where the words written so far are kept, to go on after an interruption.
    var drafts = SpeechDraft.folder

    /// Whether the model knows a language. Whisper goes by language alone, without regions.
    static func knows(_ locale: Locale) -> Bool { code(of: locale) != nil }

    /// Every language the model knows.
    static var languages: [Locale] {
        (0...whisper_lang_max_id()).compactMap { id in
            whisper_lang_str(id).map { Locale(identifier: String(cString: $0)) }
        }
    }

    private static func code(of locale: Locale) -> String? {
        guard let language = locale.language.languageCode?.identifier else { return nil }
        // Norwegian Bokmål is Whisper's Norwegian.
        let code = language == "nb" ? "no" : language
        return whisper_lang_id(code) >= 0 ? code : nil
    }

    func transcribe(_ tracks: [RecordedTrack], locale: Locale?, progress: @escaping @Sendable (Double) -> Void) async throws -> Transcript {
        let locale = if let locale { locale } else { try await language(of: tracks) }
        guard let code = Self.code(of: locale) else { throw TranscriptionError.unsupportedLocale(locale.identifier(.bcp47)) }
        SpeechDraft.clean(drafts)
        var written: [SpeechDraft] = []
        var own: [TranscriptSegment] = [], others: [TranscriptSegment] = []
        for (index, track) in tracks.enumerated() {
            let share = 1 / Double(tracks.count), from = Double(index) * share
            let opened = try await AudioReading.open(track.url, scratch: scratch)
            defer { opened.removeTemporary() }
            var draft = SpeechDraft(of: track.url, recipe: [code] + words, in: drafts)
            let sentences = HeardWord.grouped(try await words(of: opened.file, language: code, draft: &draft) { progress(from + share * 0.9 * $0) })
            written.append(draft)
            if track.role == .microphone {
                own += Voices.named(sentences, turns: [], as: track.speaker)
            } else {
                others += Voices.named(sentences, turns: sentences.isEmpty ? [] : try await turns(of: opened.file.url), as: track.speaker)
            }
        }
        progress(1)
        written.forEach { $0.remove() }
        let segments = (Echo.removed(from: own, heardIn: others).map { ($0, 0) } + others.map { ($0, 1) })
            .sorted { ($0.0.startMs, $0.1) < ($1.0.startMs, $1.1) }.map(\.0)
        return Transcript(locale: locale.identifier(.bcp47), segments: segments, engine: .whisper)
    }

    /// Who talks when. A transcript without names is better than none, so a failure here is no failure.
    private func turns(of url: URL) async throws -> [VoiceTurn] {
        guard let voices else { return [] }
        do {
            return try await VoiceSeparation.turns(of: url, models: voices)
        } catch {
            try Task.checkCancellation()
            return []
        }
    }

    /// Every word of a file with its time. Ten minutes at a time, so that a long recording does not
    /// fill the memory; each part ends at a quiet moment, and what is after it goes with the next.
    private func words(of file: AVAudioFile, language: String, draft: inout SpeechDraft, progress: @escaping @Sendable (Double) -> Void) async throws -> [HeardWord] {
        let reader = try SampleReader(file)
        let duration = reader.duration
        guard duration > 0 else { return [] }
        let prompt = words.isEmpty ? nil : words.prefix(Vocabulary.limit).joined(separator: ", ") + "."
        var heard: [HeardWord] = []
        var carried: [Float] = []
        var offset = 0.0
        while true {
            try Task.checkCancellation()
            var samples = carried
            let read = try reader.read(seconds: 600 - Double(carried.count) / SampleReader.rate)
            samples += read
            let isLast = read.isEmpty || reader.isAtEnd
            let cut = isLast ? samples.count : SampleReader.quietMoment(in: samples)
            carried = Array(samples[cut...])
            samples.removeSubrange(cut...)
            let length = Double(samples.count) / SampleReader.rate
            for piece in SpeechPieces.make(try await engine.speech(in: samples), duration: length) {
                try Task.checkCancellation()
                let start = Int((offset + piece.start) * 1000)
                if let before = draft[start] {
                    heard += before
                } else {
                    let new = try await engine.words(in: SampleReader.cut(samples, piece), language: language, prompt: prompt).map {
                        HeardWord(text: $0.text, startMs: $0.startMs + start, endMs: $0.endMs + start)
                    }
                    draft.keep(new, at: start)
                    heard += new
                }
                progress(min((offset + piece.end) / duration, 1))
            }
            offset += length
            if isLast { break }
        }
        progress(1)
        return heard
    }

    /// The language spoken: heard in the longest moments of speech of several parts of every track,
    /// so neither a silent microphone nor a greeting in another language decides it.
    func language(of tracks: [RecordedTrack]) async throws -> Locale {
        var heard: [String: Double] = [:]
        for track in tracks {
            let opened = try await AudioReading.open(track.url, scratch: scratch)
            defer { opened.removeTemporary() }
            for part in [0.15, 0.4, 0.65, 0.9] {
                let reader = try SampleReader(opened.file)
                let window = 60.0
                if reader.duration <= window, part > 0.15 { break }
                reader.skip(to: max(0, min(reader.duration * part, reader.duration - window)))
                let samples = try reader.read(seconds: window)
                let pieces = SpeechPieces.make(try await engine.speech(in: samples), duration: Double(samples.count) / SampleReader.rate)
                guard let longest = pieces.max(by: { $0.length < $1.length }), longest.length >= 1 else { continue }
                for (language, likely) in try await engine.languages(of: SampleReader.cut(samples, longest)) {
                    heard[language, default: 0] += Double(likely) * longest.length
                }
            }
        }
        return Self.language(heard, preferred: preferredLanguages)
    }

    /// The language with the most votes, in the person's own form (`es-ES`). One of theirs wins over a
    /// close one that is not, such as Spanish over Galician.
    static func language(_ votes: [String: Double], preferred: [String]) -> Locale {
        let own = preferred.map(Locale.init(identifier:))
        func form(_ code: String) -> Locale? { own.first { Self.code(of: $0) == code } }
        guard let best = votes.max(by: { ($0.value, $1.key) < ($1.value, $0.key) }), best.value > 0 else {
            return own.first(where: knows) ?? Locale(identifier: "en")
        }
        let mine = votes.filter { form($0.key) != nil }.max { ($0.value, $1.key) < ($1.value, $0.key) }
        if let mine, mine.value * 2 >= best.value, let locale = form(mine.key) { return locale }
        return Locale(identifier: best.key)
    }
}

/// The loaded models. They take one piece of audio at a time, off the main thread.
final class WhisperEngine: @unchecked Sendable {
    private let queue = DispatchQueue(label: "md.knode.whisper", qos: .utility)
    private let model: URL
    private let detector: URL
    private let useGPU: Bool
    private var context: OpaquePointer?
    private var listening: OpaquePointer?

    /// `model` writes what is said; `detector` finds when someone talks.
    init(model: URL, detector: URL, useGPU: Bool = true) {
        self.useGPU = useGPU
        self.model = model
        self.detector = detector
    }

    deinit {
        if let context { whisper_free(context) }
        if let listening { whisper_vad_free(listening) }
    }

    private static var broken: TranscriptionError {
        .assetsUnavailable(String(localized: "it could not be opened. Remove it in Settings > Recordings and download it again"))
    }

    private func loaded() throws -> OpaquePointer {
        if let context { return context }
        whisper_log_set({ _, _, _ in }, nil)
        var params = whisper_context_default_params()
        params.use_gpu = useGPU
        // The same words, a fifth faster.
        params.flash_attn = true
        guard let made = whisper_init_from_file_with_params(model.path(percentEncoded: false), params) else { throw Self.broken }
        context = made
        return made
    }

    private static var threads: Int32 { Int32(max(1, min(8, ProcessInfo.processInfo.activeProcessorCount - 2))) }

    private func run<Value: Sendable>(_ work: @escaping @Sendable () throws -> Value) async throws -> Value {
        try await withCheckedThrowingContinuation { continuation in
            queue.async { continuation.resume(with: Result(catching: work)) }
        }
    }

    /// When someone talks.
    func speech(in samples: [Float]) async throws -> [SpeechSpan] {
        guard samples.count >= 1600 else { return [] }
        return try await run { [self] in
            if listening == nil {
                whisper_log_set({ _, _, _ in }, nil)
                var params = whisper_vad_default_context_params()
                params.n_threads = 4
                params.use_gpu = false
                listening = whisper_vad_init_from_file_with_params(detector.path(percentEncoded: false), params)
            }
            guard let listening else { throw Self.broken }
            var params = whisper_vad_default_params()
            params.min_speech_duration_ms = 150
            params.min_silence_duration_ms = 200
            params.max_speech_duration_s = Float(SpeechPieces.longest - 2)
            params.speech_pad_ms = 60
            guard let found = whisper_vad_segments_from_samples(listening, params, samples, Int32(samples.count)) else { return [] }
            defer { whisper_vad_free_segments(found) }
            let end = Double(samples.count) / SampleReader.rate
            // Its times are hundredths of a second.
            return (0..<whisper_vad_segments_n_segments(found)).map { index in
                SpeechSpan(
                    start: min(max(Double(whisper_vad_segments_get_segment_t0(found, index)) / 100, 0), end),
                    end: min(Double(whisper_vad_segments_get_segment_t1(found, index)) / 100, end)
                )
            }
        }
    }

    /// How likely each language is, by its code.
    func languages(of samples: [Float]) async throws -> [String: Float] {
        try await run { [self] in
            let context = try loaded()
            guard whisper_pcm_to_mel(context, samples, Int32(samples.count), Self.threads) == 0 else { return [:] }
            var likely = [Float](repeating: 0, count: Int(whisper_lang_max_id()) + 1)
            guard whisper_lang_auto_detect(context, 0, Self.threads, &likely) >= 0 else { return [:] }
            var found: [String: Float] = [:]
            for (id, value) in likely.enumerated() where value > 0.01 {
                if let name = whisper_lang_str(Int32(id)) { found[String(cString: name)] = value }
            }
            return found
        }
    }

    /// What a run is told while it goes on.
    private final class Stop: Sendable {
        let now = Atomic(false)
    }

    /// The words of one piece, in milliseconds from its start.
    func words(in samples: [Float], language: String, prompt: String?) async throws -> [HeardWord] {
        let stop = Stop()
        return try await withTaskCancellationHandler {
            try await run { [self] in try words(in: samples, language: language, prompt: prompt, stop: stop) }
        } onCancel: {
            stop.now.store(true, ordering: .relaxed)
        }
    }

    private func words(in samples: [Float], language: String, prompt: String?, stop: Stop) throws -> [HeardWord] {
        let context = try loaded()
        // Less than a second makes it guess.
        var samples = samples
        let least = Int(SampleReader.rate * 1.2)
        if samples.count < least { samples += Array(repeating: 0, count: least - samples.count) }

        var params = whisper_full_default_params(WHISPER_SAMPLING_BEAM_SEARCH)
        params.beam_search.beam_size = 5
        params.n_threads = Self.threads
        params.print_progress = false
        params.print_realtime = false
        params.print_timestamps = false
        params.print_special = false
        params.suppress_nst = true
        params.token_timestamps = true
        // Each piece on its own: what was written for the last one never leads this one astray.
        params.no_context = true
        params.carry_initial_prompt = prompt != nil
        params.abort_callback = { data in
            data.map { Unmanaged<Stop>.fromOpaque($0).takeUnretainedValue().now.load(ordering: .relaxed) } ?? false
        }
        params.abort_callback_user_data = Unmanaged.passUnretained(stop).toOpaque()
        let status = withExtendedLifetime(stop) {
            language.withCString { language in
                params.language = language
                guard let prompt else { return whisper_full(context, params, samples, Int32(samples.count)) }
                return prompt.withCString { prompt in
                    params.initial_prompt = prompt
                    return whisper_full(context, params, samples, Int32(samples.count))
                }
            }
        }
        if stop.now.load(ordering: .relaxed) { throw CancellationError() }
        guard status == 0 else { throw TranscriptionError.unreadableAudio(String(localized: "Whisper error \(String(status))")) }

        let end = whisper_token_eot(context)
        let spaced = !["zh", "ja", "th", "lo", "my", "km", "yue"].contains(language)
        var words: [HeardWord] = []
        for segment in 0..<whisper_full_n_segments(context) {
            // A letter may come in several tokens, and a word too.
            var bytes: [UInt8] = [], start = 0, last = 0, sure: Float = 0, count: Float = 0
            var written: [HeardWord] = []
            func flush() {
                guard !bytes.isEmpty else { return }
                written.append(HeardWord(text: String(decoding: bytes, as: UTF8.self), startMs: start, endMs: max(last, start)))
                bytes = []
            }
            for index in 0..<whisper_full_n_tokens(context, segment) {
                let token = whisper_full_get_token_data(context, segment, index)
                guard token.id < end, let text = whisper_full_get_token_text(context, segment, index) else { continue }
                let piece = Array(UnsafeBufferPointer(start: text, count: strlen(text))).map(UInt8.init(bitPattern:))
                if piece.first == 32 || (!spaced && String(validating: bytes, as: UTF8.self) != nil) { flush() }
                if bytes.isEmpty { start = Int(token.t0) * 10 }
                last = Int(token.t1) * 10
                bytes += piece
                sure += token.p
                count += 1
            }
            flush()
            guard count > 0, !Self.isInvented(sure: sure / count, silence: whisper_full_get_segment_no_speech_prob(context, segment)) else { continue }
            words += written
        }
        return words
    }

    /// Whether nobody said it: the model doubts its own words, or takes the sound for silence.
    static func isInvented(sure: Float, silence: Float) -> Bool {
        sure < 0.3 || (silence > 0.6 && sure < 0.6)
    }
}

/// Reads an audio file as the 16 kHz mono samples Whisper takes, a piece at a time.
final class SampleReader {
    static let rate = 16_000.0
    private let file: AVAudioFile
    private let converter: AVAudioConverter
    private let output: AVAudioFormat
    private(set) var isAtEnd = false

    init(_ file: AVAudioFile) throws {
        self.file = file
        output = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: Self.rate, channels: 1, interleaved: false)!
        guard let converter = AVAudioConverter(from: file.processingFormat, to: output) else {
            throw TranscriptionError.unreadableAudio(String(localized: "the audio cannot be converted"))
        }
        self.converter = converter
    }

    var duration: Double { Double(file.length) / file.processingFormat.sampleRate }

    func skip(to seconds: Double) {
        file.framePosition = min(AVAudioFramePosition(seconds * file.processingFormat.sampleRate), file.length)
    }

    func read(seconds: Double) throws -> [Float] {
        let capacity = AVAudioFrameCount(max(seconds, 0) * Self.rate)
        guard capacity > 0, !isAtEnd, let buffer = AVAudioPCMBuffer(pcmFormat: output, frameCapacity: capacity) else { return [] }
        let file = file
        nonisolated(unsafe) var failure: (any Error)?
        var conversionError: NSError?
        let status = converter.convert(to: buffer, error: &conversionError) { frames, status in
            guard file.framePosition < file.length,
                  let input = AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: max(frames, 4096))
            else { status.pointee = .endOfStream; return nil }
            do { try file.read(into: input) } catch { failure = error }
            guard failure == nil, input.frameLength > 0 else { status.pointee = .endOfStream; return nil }
            status.pointee = .haveData
            return input
        }
        if let error = failure ?? conversionError { throw TranscriptionError.unreadableAudio(error.localizedDescription) }
        // The converter fills the buffer unless the file ends first.
        if status == .endOfStream || buffer.frameLength < capacity { isAtEnd = true }
        guard let channel = buffer.floatChannelData?[0] else { return [] }
        return Array(UnsafeBufferPointer(start: channel, count: Int(buffer.frameLength)))
    }

    /// The samples of a moment.
    static func cut(_ samples: [Float], _ span: SpeechSpan) -> [Float] {
        let start = min(max(Int(span.start * rate), 0), samples.count)
        return Array(samples[start..<min(max(Int(span.end * rate), start), samples.count)])
    }

    /// The quietest moment of the last thirty seconds, to cut a long recording between words.
    static func quietMoment(in samples: [Float]) -> Int {
        let window = 3200
        var best = (index: samples.count, loudness: Float.infinity)
        var index = max(0, samples.count - Int(30 * rate))
        while index + window <= samples.count {
            let value = loudness(samples[index..<index + window])
            if value < best.loudness { best = (index + window / 2, value) }
            index += window / 2
        }
        return best.index
    }

    private static func loudness(_ samples: ArraySlice<Float>) -> Float {
        (samples.reduce(0) { $0 + $1 * $1 } / Float(max(samples.count, 1))).squareRoot()
    }
}
