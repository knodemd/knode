import Foundation
@testable import Knode
import Testing

/// Writes a recording with the real models, to measure a device. It needs them in the folder of the app
/// (Application Support/Speech Models) and a recording in its temporary folder, both copied with
/// `xcrun devicectl device copy to`, and TEST_RUNNER_KNODE_MANUAL_SPEECH with the name of the recording.
struct RealSpeechTests {
    static let recording = ProcessInfo.processInfo.environment["KNODE_MANUAL_SPEECH"]

    @Test(.enabled(if: recording != nil, "Set KNODE_MANUAL_SPEECH"))
    func writesARecordingOnThisDevice() async throws {
        let folder = URL.applicationSupportDirectory.appending(path: "Speech Models", directoryHint: .isDirectory)
        #expect(SpeechModel.transcription.missing(in: folder).isEmpty)
        let audio = FileManager.default.temporaryDirectory.appending(path: try #require(Self.recording))
        let transcriber = DeviceTranscriber(words: { [] }, models: { folder }, voices: { folder })
        let peak = Task.detached { () -> Int in
            var most = 0
            while !Task.isCancelled {
                most = max(most, Self.footprint())
                try? await Task.sleep(for: .milliseconds(200))
            }
            return most
        }
        let clock = ContinuousClock.now
        let transcript = try await transcriber.transcribe([RecordedTrack(role: .mixed, url: audio)], locale: nil) { _ in }
        let time = ContinuousClock.now - clock
        peak.cancel()
        print("MANUAL speech: \(time), \(await peak.value / 1_048_576) MB at most, \(transcript.locale)")
        for segment in transcript.segments { print("MANUAL [\(segment.startMs)-\(segment.endMs)] \(segment.speaker ?? "?"): \(segment.text)") }
        #expect(!transcript.segments.isEmpty)
    }

    /// The memory iOS counts against the app, in bytes.
    private static func footprint() -> Int {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        let status = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) { task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count) }
        }
        return status == KERN_SUCCESS ? Int(info.phys_footprint) : 0
    }
}
