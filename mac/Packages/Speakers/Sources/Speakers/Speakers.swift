import CoreML
import FluidAudio
import Foundation

/// A stretch of a recording where one person talks, in milliseconds from its start.
public struct VoiceTurn: Hashable, Sendable {
    /// Who, as the recording knows them: the same text for the same voice.
    public var voice: String
    public var startMs: Int
    public var endMs: Int

    public init(voice: String, startMs: Int, endMs: Int) {
        self.voice = voice
        self.startMs = startMs
        self.endMs = endMs
    }
}

/// Tells the voices of a recording apart, on the device.
public enum VoiceSeparation {
    /// Where the version of the models is written, in their folder.
    public static let revisionFile = "speaker-diarization/.fluidaudio-revision"

    /// The version of the models this FluidAudio asks for. It refuses any other.
    public static var revision: String { Repo.diarizer.revision }

    /// The turns of each voice of an audio file, in time order. `models` is the folder that has
    /// `speaker-diarization`, of the version `revision`; nothing is ever downloaded here.
    @concurrent
    public static func turns(of audio: URL, models: URL, revision: String) async throws -> [VoiceTurn] {
        ModelHub.offlineMode = true
        // FluidAudio takes models only with a file that says their version. It writes it when it
        // downloads them; the app downloads them itself, each checked against its checksum.
        try Data((revision + "\n").utf8).write(
            to: models.appending(path: Self.revisionFile), options: .atomic
        )
        let manager = OfflineDiarizerManager(config: .default)
        // Loaded here, not with `prepareModels`: that one deletes the models when they do not open.
        // Never on the graphics chip, which iOS takes from an app that leaves the screen.
        let configuration = MLModelConfiguration()
        configuration.computeUnits = .cpuAndNeuralEngine
        manager.initialize(models: try await OfflineDiarizerModels.load(from: models, configuration: configuration))
        let result = try await manager.process(audio)
        return result.segments
            .map { VoiceTurn(voice: $0.speakerId, startMs: Int($0.startTimeSeconds * 1000), endMs: Int($0.endTimeSeconds * 1000)) }
            .sorted { ($0.startMs, $0.endMs) < ($1.startMs, $1.endMs) }
    }
}
