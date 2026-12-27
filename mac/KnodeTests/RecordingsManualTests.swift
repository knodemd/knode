import Foundation
import FoundationModels
import Testing
@testable import Knode

/// Checks against the real on-device models, run by hand only: they download speech assets and
/// depend on Apple Intelligence. Make a Spanish file (the voice is Mónica, with the accent: `say`
/// falls back to an English voice for `Monica`) and point the test at it:
///
///     say -v Mónica -o /tmp/x.aiff "Hola a todos. Hemos decidido lanzar la versión el viernes catorce."
///     TEST_RUNNER_KNODE_MANUAL_AUDIO=/tmp/x.aiff xcodebuild … test -only-testing:KnodeTests/RecordingsManualTests
struct RecordingsManualTests {
    static let audio = ProcessInfo.processInfo.environment["KNODE_MANUAL_AUDIO"]

    @Test(.enabled(if: audio != nil, "Set KNODE_MANUAL_AUDIO to a Spanish audio file"))
    func transcribesSpanishOnTheDevice() async throws {
        let url = URL(filePath: try #require(Self.audio))
        let transcript = try await SpeechAnalyzerTranscriber().transcribe(
            [RecordedTrack(role: .mixed, url: url)],
            locale: Locale(identifier: "es-ES")
        ) { _ in }
        print("MANUAL transcript (\(transcript.locale)):", transcript.segments.map { "[\($0.startMs)-\($0.endMs)] \($0.text)" })
        #expect(transcript.locale.hasPrefix("es"))
        #expect(!transcript.segments.isEmpty)
        #expect(transcript.text.localizedCaseInsensitiveContains("viernes"))

        let summarizer = FoundationModelsSummarizer()
        let availability = await summarizer.availability(for: transcript)
        print("MANUAL Foundation Models availability:", availability, "context size:", SystemLanguageModel.default.contextSize)
        if availability == .available {
            let summary = try await summarizer.summarize(transcript) { _ in }
            print("MANUAL minutes:", summary)
        }
    }

    /// The person's own words, and a language only Whisper knows. `KNODE_MANUAL_WORDS` is an English
    /// file that says "Quillarn", "Zethro Vask" and "Brightle"; `KNODE_MANUAL_WHISPER` is the model and
    /// `KNODE_MANUAL_BULGARIAN` a Bulgarian file (the voice is Daria).
    static let words = ProcessInfo.processInfo.environment["KNODE_MANUAL_WORDS"]
    static let whisper = ProcessInfo.processInfo.environment["KNODE_MANUAL_WHISPER"]
    static let bulgarian = ProcessInfo.processInfo.environment["KNODE_MANUAL_BULGARIAN"]

    @Test(.enabled(if: words != nil, "Set KNODE_MANUAL_WORDS"))
    func writesThePersonsOwnWords() async throws {
        let track = RecordedTrack(role: .mixed, url: URL(filePath: try #require(Self.words)))
        let transcriber = DeviceTranscriber(words: { ["Quillarn", "Zethro Vask", "Brightle"] }, models: { nil })
        let transcript = try await transcriber.transcribe([track], locale: Locale(identifier: "en-US")) { _ in }
        print("MANUAL words:", transcript.segments.map { "[\($0.startMs)-\($0.endMs)] \($0.text)" })
        #expect(transcript.text.contains("Zethro Vask") && transcript.text.contains("Quillarn"))
    }

    @Test(.enabled(if: whisper != nil && bulgarian != nil, "Set KNODE_MANUAL_WHISPER (the models folder) and KNODE_MANUAL_BULGARIAN"))
    func transcribesWithWhisperWhatAppleDoesNotKnow() async throws {
        let track = RecordedTrack(role: .mixed, url: URL(filePath: try #require(Self.bulgarian)))
        let model = URL(filePath: try #require(Self.whisper))
        // The language is heard, since the person speaks one Apple does not know.
        let transcriber = DeviceTranscriber(words: { [] }, preferredLanguages: { ["en-US", "bg-BG"] }, models: { model })
        let start = Date()
        let transcript = try await transcriber.transcribe([track], locale: nil) { _ in }
        print("MANUAL whisper (\(transcript.locale), \(Date().timeIntervalSince(start)) s):", transcript.segments.map { "[\($0.startMs)-\($0.endMs)] \($0.text)" })
        #expect(transcript.locale == "bg-BG")
        #expect(transcript.engine == .whisper)
        #expect(transcript.text.localizedCaseInsensitiveContains("петък"))

        let long = Task { try await transcriber.transcribe([track], locale: Locale(identifier: "bg")) { _ in } }
        try await Task.sleep(for: .milliseconds(300))
        long.cancel()
        await #expect(throws: CancellationError.self) { _ = try await long.value }
    }
}
