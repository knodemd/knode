import AVFoundation
import Foundation
import Synchronization
import whisper

/// Transcription with whisper.cpp and a model on this Mac, for the languages Apple's speech
/// recognition does not know.
struct WhisperTranscriber: TrackTranscriber {
    let engine: WhisperEngine
    var words: [String] = []
    var scratch: URL = FileManager.default.temporaryDirectory.appending(path: "Knode Decoding", directoryHint: .isDirectory)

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

    func resolveLocale(_ preferred: Locale?) async throws -> Locale {
        guard let preferred else { return Locale(identifier: "en") }
        guard Self.knows(preferred) else { throw TranscriptionError.unsupportedLocale(preferred.identifier(.bcp47)) }
        return preferred
    }

    /// The language spoken in the middle of the file.
    func language(of url: URL) async throws -> Locale? {
        let opened = try await AudioReading.open(url, scratch: scratch)
        defer { opened.removeTemporary() }
        let reader = try SampleReader(opened.file)
        reader.skip(to: max(0, reader.duration / 2 - 15))
        let samples = try reader.read(seconds: 30)
        guard !SampleReader.isSilent(samples) else { return nil }
        return try await engine.language(of: samples).map { Locale(identifier: $0) }
    }

    func segments(of url: URL, locale: Locale, progress: @escaping @Sendable (Double) -> Void) async throws -> [TranscriptSegment] {
        guard let code = Self.code(of: locale) else { throw TranscriptionError.unsupportedLocale(locale.identifier(.bcp47)) }
        let opened = try await AudioReading.open(url, scratch: scratch)
        defer { opened.removeTemporary() }
        let reader = try SampleReader(opened.file)
        let duration = reader.duration
        guard duration > 0 else { return [] }
        let prompt = words.isEmpty ? nil : words.prefix(Vocabulary.limit).joined(separator: ", ") + "."
        var segments: [TranscriptSegment] = []
        var carried: [Float] = []
        var offset = 0.0
        // Ten minutes at a time, so a long recording does not fill the memory; each piece ends at a
        // quiet moment, and what is after it goes with the next.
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
            if !SampleReader.isSilent(samples) {
                let from = offset
                let heard = try await engine.transcribe(samples, language: code, prompt: prompt) { value in
                    progress(min((from + length * value) / duration, 0.99))
                }
                for segment in heard where !SampleReader.isSilent(samples, from: segment.startMs, to: segment.endMs) {
                    var segment = segment
                    segment.startMs += Int(offset * 1000)
                    segment.endMs += Int(offset * 1000)
                    segments.append(segment)
                }
            }
            offset += length
            progress(min(offset / duration, 0.99))
            if isLast { break }
        }
        progress(1)
        return segments
    }
}

/// A loaded Whisper model. It runs one piece of audio at a time, off the main thread.
final class WhisperEngine: @unchecked Sendable {
    private let queue = DispatchQueue(label: "md.knode.whisper", qos: .utility)
    private let model: URL
    private var context: OpaquePointer?

    init(model: URL) { self.model = model }

    deinit { if let context { whisper_free(context) } }

    /// What the callbacks of a run need: whether to stop, and where to say how far it is.
    private final class Run: Sendable {
        let stopped = Atomic(false)
        let progress: @Sendable (Double) -> Void
        init(progress: @escaping @Sendable (Double) -> Void) { self.progress = progress }
    }

    private func loaded() throws -> OpaquePointer {
        if let context { return context }
        whisper_log_set({ _, _, _ in }, nil)
        guard let made = whisper_init_from_file_with_params(model.path(percentEncoded: false), whisper_context_default_params()) else {
            throw TranscriptionError.assetsUnavailable(String(localized: "the Whisper model could not be opened. Remove it in Settings > Recordings and download it again"))
        }
        context = made
        return made
    }

    private static var threads: Int32 { Int32(max(1, min(8, ProcessInfo.processInfo.activeProcessorCount - 2))) }

    func language(of samples: [Float]) async throws -> String? {
        try await withCheckedThrowingContinuation { continuation in
            queue.async {
                continuation.resume(with: Result {
                    let context = try self.loaded()
                    guard whisper_pcm_to_mel(context, samples, Int32(samples.count), Self.threads) == 0 else { return nil }
                    let id = whisper_lang_auto_detect(context, 0, Self.threads, nil)
                    return id >= 0 ? whisper_lang_str(id).map { String(cString: $0) } : nil
                })
            }
        }
    }

    func transcribe(_ samples: [Float], language: String, prompt: String?, progress: @escaping @Sendable (Double) -> Void) async throws -> [TranscriptSegment] {
        let run = Run(progress: progress)
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                queue.async {
                    continuation.resume(with: Result { try self.run(run, samples, language: language, prompt: prompt) })
                }
            }
        } onCancel: {
            run.stopped.store(true, ordering: .relaxed)
        }
    }

    private func run(_ run: Run, _ samples: [Float], language: String, prompt: String?) throws -> [TranscriptSegment] {
        let context = try loaded()
        var params = whisper_full_default_params(WHISPER_SAMPLING_GREEDY)
        params.n_threads = Self.threads
        params.print_progress = false
        params.print_realtime = false
        params.print_timestamps = false
        params.print_special = false
        params.suppress_nst = true
        params.carry_initial_prompt = prompt != nil
        let pointer = Unmanaged.passUnretained(run).toOpaque()
        params.abort_callback = { data in
            data.map { Unmanaged<Run>.fromOpaque($0).takeUnretainedValue().stopped.load(ordering: .relaxed) } ?? false
        }
        params.abort_callback_user_data = pointer
        params.progress_callback = { _, _, percent, data in
            data.map { Unmanaged<Run>.fromOpaque($0).takeUnretainedValue().progress(Double(percent) / 100) }
        }
        params.progress_callback_user_data = pointer

        let status = withExtendedLifetime(run) {
            language.withCString { language in
                params.language = language
                guard let prompt else { return whisper_full(context, params, samples, Int32(samples.count)) }
                return prompt.withCString { prompt in
                    params.initial_prompt = prompt
                    return whisper_full(context, params, samples, Int32(samples.count))
                }
            }
        }
        if run.stopped.load(ordering: .relaxed) { throw CancellationError() }
        guard status == 0 else { throw TranscriptionError.unreadableAudio(String(localized: "Whisper error \(String(status))")) }
        return (0..<whisper_full_n_segments(context)).compactMap { index in
            guard let text = whisper_full_get_segment_text(context, index) else { return nil }
            let said = String(cString: text).trimmingCharacters(in: .whitespacesAndNewlines)
            guard !said.isEmpty else { return nil }
            let start = Int(whisper_full_get_segment_t0(context, index)) * 10
            return TranscriptSegment(startMs: start, endMs: max(Int(whisper_full_get_segment_t1(context, index)) * 10, start), speaker: nil, text: said)
        }
    }
}

/// Reads an audio file as the 16 kHz mono samples Whisper takes, a piece at a time.
final class SampleReader {
    static let rate = 16_000.0
    /// Quieter than about -56 dB: nobody is talking. Whisper writes words that nobody said over
    /// silence, such as the other side's track of a call where only one person talks.
    private static let silence: Float = 0.0016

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

    /// Whether nobody talks between two moments: its loudest tenth of a second is silence.
    static func isSilent(_ samples: [Float], from startMs: Int = 0, to endMs: Int = .max) -> Bool {
        let start = min(max(0, startMs * 16), samples.count)
        let end = endMs == .max ? samples.count : min(max(endMs * 16, start), samples.count)
        var index = start
        while index < end {
            let next = min(index + 1600, end)
            if loudness(samples[index..<next]) > silence { return false }
            index = next
        }
        return true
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
