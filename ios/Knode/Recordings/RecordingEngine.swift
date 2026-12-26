/// Who wrote a transcript or minutes, under the names the Mac app writes too. There it is beside the
/// store of the Mac app, which this app has not.
struct RecordingEngine: Hashable, Sendable {
    static let speech = RecordingEngine(name: "Apple SpeechAnalyzer", id: "apple-speech")
    static let whisper = RecordingEngine(name: "Whisper", id: "whisper")
    static let minutes = RecordingEngine(name: "Apple Foundation Models", id: "apple-foundation-models")

    var name: String
    var id: String
}
