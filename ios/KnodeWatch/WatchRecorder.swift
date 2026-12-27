import AVFoundation
import Observation
import WatchKit

/// Records on the watch. It goes on with the wrist down or another app in front, and only starts
/// when the person asks for it. What it records goes to the ``WatchOutbox``.
@MainActor
@Observable
final class WatchRecorder: NSObject {
    static let shared = WatchRecorder()

    enum Phase: Equatable { case idle, recording, paused }

    enum Problem: Error { case noPermission, cannotRecord }

    private(set) var phase: Phase = .idle
    private(set) var recording: WatchLink.Recording?
    /// Seconds recorded before the last pause, and when it last went on.
    private(set) var before: TimeInterval = 0
    private(set) var resumedAt: Date?
    var problem: Problem?

    /// Asked for from outside the app before the person read what recording means.
    var waitsForConsent = false

    @ObservationIgnored private let outbox: WatchOutbox
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private var recorder: AVAudioRecorder?
    @ObservationIgnored private var isStarting = false

    init(outbox: WatchOutbox = .shared, defaults: UserDefaults = .standard) {
        self.outbox = outbox
        self.defaults = defaults
        hasConsent = defaults.bool(forKey: "recordingConsent")
        super.init()
        NotificationCenter.default.addObserver(self, selector: #selector(interrupted), name: AVAudioSession.interruptionNotification, object: nil)
    }

    /// Whether the person read that everyone has to agree.
    private(set) var hasConsent: Bool

    func consent() {
        hasConsent = true
        defaults.set(true, forKey: "recordingConsent")
        if waitsForConsent {
            waitsForConsent = false
            Task { await start(.voiceNote) }
        }
    }

    func elapsed(at date: Date) -> TimeInterval {
        before + (resumedAt.map { max(0, date.timeIntervalSince($0)) } ?? 0)
    }

    func start(_ kind: WatchLink.Kind) async {
        guard phase == .idle, !isStarting else { return }
        guard hasConsent else { waitsForConsent = true; return }
        isStarting = true
        defer { isStarting = false }
        problem = nil
        guard await AVAudioApplication.requestRecordPermission() else { problem = .noPermission; return }
        let recording = outbox.draft(kind)
        do {
            try Self.takeMicrophone()
            let file = try outbox.prepare(recording)
            // AAC in frames of its own (ADTS): a file cut short by a flat battery still plays. Small,
            // as it goes to the iPhone over Bluetooth: about 14 MB an hour, more than speech needs.
            let recorder = try AVAudioRecorder(url: file, settings: [
                AVFormatIDKey: kAudioFormatMPEG4AAC, AVSampleRateKey: 24_000, AVNumberOfChannelsKey: 1,
                AVEncoderBitRateKey: 32_000,
            ])
            recorder.delegate = self
            guard recorder.record() else { throw Problem.cannotRecord }
            self.recorder = recorder
            self.recording = recording
            before = 0
            resumedAt = .now
            phase = .recording
            WKInterfaceDevice.current().play(.start)
        } catch {
            outbox.discard(recording.id)
            problem = .cannotRecord
            Self.leaveMicrophone()
        }
    }

    private static func takeMicrophone() throws {
        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.record, mode: .default)
        try session.setActive(true)
    }

    private static func leaveMicrophone() {
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    func pause() {
        guard phase == .recording else { return }
        recorder?.pause()
        before = elapsed(at: .now)
        resumedAt = nil
        phase = .paused
    }

    func resume() {
        guard phase == .paused else { return }
        try? Self.takeMicrophone()
        guard recorder?.record() == true else { problem = .cannotRecord; return }
        problem = nil
        resumedAt = .now
        phase = .recording
    }

    /// Ends it and sends it to the iPhone.
    func stop() {
        guard let recording else { return }
        close()
        WKInterfaceDevice.current().play(.stop)
        outbox.send(recording.id)
    }

    /// Ends it and throws it away.
    func discard() {
        guard let recording else { return }
        close()
        outbox.discard(recording.id)
    }

    private func close() {
        recorder?.delegate = nil
        recorder?.stop()
        recorder = nil
        recording = nil
        resumedAt = nil
        before = 0
        phase = .idle
        Self.leaveMicrophone()
    }

    /// A call or Siri takes the microphone: what is recorded stays, and it goes on afterwards when
    /// the system says it may.
    @objc nonisolated private func interrupted(_ notification: Notification) {
        guard let value = notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
              let type = AVAudioSession.InterruptionType(rawValue: value) else { return }
        let options = AVAudioSession.InterruptionOptions(rawValue: notification.userInfo?[AVAudioSessionInterruptionOptionKey] as? UInt ?? 0)
        Task { @MainActor in
            switch type {
            case .began:
                guard phase == .recording else { return }
                pause()
                wasInterrupted = true
                WKInterfaceDevice.current().play(.notification)
            case .ended:
                if wasInterrupted, options.contains(.shouldResume) { resume() }
                wasInterrupted = false
            @unknown default: break
            }
        }
    }

    @ObservationIgnored private var wasInterrupted = false

    #if DEBUG
    /// Shows the screen of a recording without a microphone, for pictures of it.
    func pretend(_ seconds: TimeInterval) {
        hasConsent = true
        outbox.use(.init(space: "s", spaceName: "Work", projects: [.init(id: "p", title: "A project with a long name")]))
        outbox.project = "p"
        recording = outbox.draft(.meeting)
        before = seconds
        resumedAt = .now
        phase = .recording
    }
    #endif
}

extension WatchRecorder: AVAudioRecorderDelegate {
    /// The watch is full, or the microphone failed: what there is, is kept.
    nonisolated func audioRecorderEncodeErrorDidOccur(_ recorder: AVAudioRecorder, error: (any Error)?) {
        Task { @MainActor in failed() }
    }

    nonisolated func audioRecorderDidFinishRecording(_ recorder: AVAudioRecorder, successfully: Bool) {
        Task { @MainActor in failed() }
    }

    private func failed() {
        guard phase != .idle else { return }
        stop()
        problem = .cannotRecord
    }
}
