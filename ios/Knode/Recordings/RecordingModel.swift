import AVFoundation
import KnodeCore
import Observation
import UIKit

/// Records a voice note or a meeting in a room, and turns what was said into text on this device.
///
/// Nothing is recorded unless the person starts it, and a red bar shows over every screen for as
/// long as it records. The sound is written to a file that can be read up to its last second: if the
/// app is ended while recording, the next launch saves what there is.
@MainActor
@Observable
final class RecordingModel: NSObject {
    enum Kind: String, Codable, CaseIterable, Identifiable {
        case voiceNote, meeting
        var id: String { rawValue }
    }

    enum Phase: Equatable { case idle, recording, paused, saving }

    /// What is written beside the sound, to save it after an interruption.
    struct Slip: Codable {
        var kind: Kind
        var space: String
        var project: String?
        var title: String
        var startedAt: Date
        /// Recorded on the Apple Watch. Missing in those written before there was one.
        var isFromWatch: Bool?
    }

    /// Where the sound of a recording is until it is in a space.
    nonisolated static var folder: URL { .applicationSupportDirectory.appending(path: "Recordings", directoryHint: .isDirectory) }

    private(set) var phase: Phase = .idle
    private(set) var kind: Kind = .voiceNote
    /// Seconds recorded, pauses left out.
    private(set) var elapsed: TimeInterval = 0
    /// The last levels of the microphone, from 0 to 1, for the meter.
    private(set) var levels: [Float] = Array(repeating: 0, count: RecordingModel.bars)
    /// The space it goes to, chosen before starting.
    private(set) var spaceName = ""
    /// The recording being turned into text, and how far it is.
    private(set) var transcribing: (id: Node.ID, progress: Double)?
    /// Whether another app, such as a call, stopped it.
    private(set) var wasInterrupted = false
    /// Recordings that are safe on this device but could not go into a space.
    private(set) var stuck: [Stuck] = []

    struct Stuck: Identifiable, Equatable {
        var file: URL
        var title: String
        var startedAt: Date
        var reason: String
        var id: URL { file }
    }

    static let bars = 40

    let settings: SharedSettings
    /// The models that write recordings best. Until they are here, Apple's recognition does.
    let speech: SpeechModelStore
    @ObservationIgnored weak var app: AppModel?
    @ObservationIgnored private let folder: URL
    @ObservationIgnored private let transcriber: any Transcriber
    /// None in the tests, which must not ask for permissions.
    @ObservationIgnored private let notices: (any RecordingTelling)?
    /// What shows outside the app: on the Lock Screen and in the Dynamic Island.
    @ObservationIgnored private let live: RecordingLive?
    /// Whether the person has the app in front, and so sees what it says.
    @ObservationIgnored private let isInFront: @MainActor () -> Bool
    /// A start waits for the person to allow the microphone.
    @ObservationIgnored private var starting = false
    /// The recording that was just stopped, until it is known what became of its text.
    @ObservationIgnored private var following: (id: Node.ID, hasText: Bool?)?
    @ObservationIgnored private var recorder: AVAudioRecorder?
    /// The size of the file when it last grew, and when that was.
    @ObservationIgnored private var growth: (bytes: Int, at: ContinuousClock.Instant) = (0, .now)
    @ObservationIgnored private var slip: Slip?
    /// The space of the recording that is going on or being saved.
    private var target: String?
    @ObservationIgnored private var meter: Task<Void, Never>?
    @ObservationIgnored private var processing: Task<Void, Never>?
    /// How many times it was told to stop, so what was waiting its turn then stops too.
    @ObservationIgnored private var pauses = 0
    @ObservationIgnored private var recovering = false
    /// The spaces, other than the open one, that got a recording still to be turned into text.
    @ObservationIgnored private var landed: Set<String> = []
    /// Another one came while it looked at the folder: it looks again.
    @ObservationIgnored private var looksAgain = false
    @ObservationIgnored private var waiting: Task<Void, Never>?

    init(settings: SharedSettings, folder: URL? = nil, speech: SpeechModelStore? = nil, transcriber: (any Transcriber)? = nil,
         notices: (any RecordingTelling)? = nil, live: RecordingLive? = nil,
         isInFront: @escaping @MainActor () -> Bool = { UIApplication.shared.applicationState == .active }) {
        self.settings = settings
        self.isInFront = isInFront
        // The system goes on with the download while the app sleeps.
        let speech = speech ?? SpeechModelStore(
            folder: .applicationSupportDirectory.appending(path: "Speech Models", directoryHint: .isDirectory),
            configuration: .background(withIdentifier: "md.knode.speech"),
            voices: SpeechModelStore(model: .voices, folder: .applicationSupportDirectory.appending(path: "Speech Models", directoryHint: .isDirectory))
        )
        speech.mobileData = settings.speechMobileData
        self.speech = speech
        self.folder = folder ?? Self.folder
        self.transcriber = transcriber ?? DeviceTranscriber(
            models: { await speech.state == .ready ? speech.folder : nil },
            voices: { await speech.voices?.ready() },
            mayUseGPU: { await UIApplication.shared.applicationState != .background }
        )
        self.notices = notices ?? (folder == nil ? RecordingNotices() : nil)
        self.live = live ?? (folder == nil ? RecordingLive() : nil)
        super.init()
        NotificationCenter.default.addObserver(self, selector: #selector(interrupted), name: AVAudioSession.interruptionNotification, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(routeChanged), name: AVAudioSession.routeChangeNotification, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(closing), name: UIApplication.willTerminateNotification, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(servicesReset), name: AVAudioSession.mediaServicesWereResetNotification, object: nil)
    }

    var isRecording: Bool { phase == .recording || phase == .paused }

    /// Whether a recording is going into the space with this id: it cannot be deleted now.
    func isBusy(with space: String) -> Bool { phase != .idle && target == space }

    // MARK: Recording

    /// Whether it can start with the app away: nothing is left to ask the person, and it shows
    /// outside the app that it records, without which iOS stops it.
    var canStartOutside: Bool {
        phase == .idle && settings.recordingConsent && AVAudioApplication.shared.recordPermission == .granted && live?.isAllowed == true
    }

    /// Starts recording into a space. The person has read the consent explanation before.
    func start(_ kind: Kind, title: String, in space: SpaceRef, project: Node.ID?) async throws {
        guard phase == .idle, !starting, settings.recordingConsent else { return }
        starting = true
        defer { starting = false }
        guard await AVAudioApplication.requestRecordPermission() else { throw RecordingError.noPermission }
        try Self.takeMicrophone()
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)

        let name = UUID().uuidString
        let slip = Slip(kind: kind, space: space.id, project: project, title: title, startedAt: .now)
        try JSONEncoder().encode(slip).write(to: folder.appending(path: "\(name).json"))
        // AAC in frames of its own (ADTS): a file cut short by a crash still plays.
        let recorder = try AVAudioRecorder(url: folder.appending(path: "\(name).aac"), settings: [
            AVFormatIDKey: kAudioFormatMPEG4AAC, AVSampleRateKey: 44_100, AVNumberOfChannelsKey: 1,
            AVEncoderBitRateKey: 64_000,
        ])
        recorder.isMeteringEnabled = true
        recorder.delegate = self
        // Before it records: iOS holds the haptics while something does.
        if isInFront() { UINotificationFeedbackGenerator().notificationOccurred(.success) }
        guard recorder.record() else {
            remove(recorder.url)
            throw RecordingError.cannotRecord
        }
        self.recorder = recorder
        target = space.id
        growth = (0, .now)
        self.slip = slip
        following = nil
        self.kind = kind
        spaceName = space.name
        elapsed = 0
        wasInterrupted = false
        phase = .recording
        // Where nothing else shows outside the app, the notice of a pause is needed from now on.
        if live?.start(name, kind == .meeting ? .meeting : .voiceNote, title: title) != true, isInFront() { notices?.ask() }
        meter = Task { [weak self] in
            while !Task.isCancelled {
                self?.tick()
                // With the screen off nobody sees the meter.
                let isSeen = self?.isInFront() == true
                try? await Task.sleep(for: isSeen ? .milliseconds(80) : .seconds(1))
            }
        }
    }

    private func tick() {
        guard let recorder, phase == .recording else { return }
        recorder.updateMeters()
        elapsed = recorder.currentTime
        let level = max(0, min(1, (recorder.averagePower(forChannel: 0) + 50) / 50))
        levels.removeFirst()
        levels.append(level)
        live?.stillRecording(elapsed)
        watch(recorder)
    }

    private static func takeMicrophone() throws {
        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.playAndRecord, mode: .default, options: [.allowBluetoothHFP, .defaultToSpeaker])
        try session.setActive(true)
    }

    /// The clock of a recorder goes on when nothing reaches its file: only the file tells whether
    /// it records. Once it stops growing the microphone is taken back, and if that does not help
    /// the recording is saved as it is and the person told.
    private func watch(_ recorder: AVAudioRecorder) {
        let bytes = (try? FileManager.default.attributesOfItem(atPath: recorder.url.path(percentEncoded: false))[.size] as? Int) ?? 0
        if bytes > growth.bytes { growth = (bytes, .now); return }
        let still = growth.at.duration(to: .now)
        // A call stops the recorder a moment before it is announced.
        if still > .seconds(12) || (still > .seconds(3) && !recorder.isRecording) { fail() } else if still > .seconds(4) { reclaim() }
    }

    /// Something in the app or out of it changed the audio session under the recorder.
    private func reclaim() {
        guard phase == .recording, let recorder, AVAudioSession.sharedInstance().category != .playAndRecord || !recorder.isRecording else { return }
        // The recorder takes the new session only from a new start; the file goes on.
        recorder.pause()
        try? Self.takeMicrophone()
        if !recorder.record() { fail() }
    }

    /// It cannot go on: what there is, is saved, and the person told.
    private func fail() {
        guard isRecording else { return }
        app?.error = String(localized: "The recording stopped, because the microphone or the storage failed. What was recorded until then is saved.")
        if !isInFront(), let title = slip?.title { notices?.stopped(title) }
        Task { await stop() }
    }

    /// The person closes the app while it records. The sound is saved at the next start.
    @objc nonisolated private func closing(_ notification: Notification) {
        MainActor.assumeIsolated {
            guard isRecording, let recorder, let title = slip?.title else { return }
            let isShown = live?.isShown == true
            recorder.delegate = nil
            recorder.stop()
            live?.cut()
            if !isShown { notices?.stopped(title) }
        }
    }

    @objc nonisolated private func routeChanged(_ notification: Notification) {
        Task { @MainActor in reclaim() }
    }

    @objc nonisolated private func servicesReset(_ notification: Notification) {
        Task { @MainActor in fail() }
    }

    func pause() {
        guard phase == .recording else { return }
        recorder?.pause()
        phase = .paused
        live?.paused(elapsed)
        if isInFront() { UIImpactFeedbackGenerator(style: .medium).impactOccurred() }
    }

    /// Goes on. False when something still has the microphone, such as a call.
    @discardableResult
    func resume() -> Bool {
        guard phase == .paused, let recorder else { return false }
        if isInFront() { UIImpactFeedbackGenerator(style: .medium).impactOccurred() }
        do { try Self.takeMicrophone() } catch { return stayPaused() }
        guard recorder.record() else { return stayPaused() }
        growth.at = .now
        phase = .recording
        wasInterrupted = false
        notices?.forgetPause()
        live?.recording(elapsed)
        return true
    }

    private func stayPaused() -> Bool {
        wasInterrupted = true
        live?.interrupted(elapsed, alerts: false)
        return false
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
                if phase == .recording {
                    pause()
                    wasInterrupted = true
                    // In front, the screen says it. The Live Activity stays until it goes on; where
                    // there is none, a notice says it once.
                    let isShown = live?.isShown == true
                    live?.interrupted(elapsed, alerts: !isInFront())
                    if !isInFront(), !isShown, let title = slip?.title { notices?.paused(title) }
                }
            case .ended:
                if wasInterrupted, options.contains(.shouldResume) { resume() }
            @unknown default: break
            }
        }
    }

    /// Stops and saves it. Returns its note. With the app away, such as from the Lock Screen, iOS
    /// gives it a moment to save it and to start with its text.
    @discardableResult
    func stop() async -> Node.ID? {
        guard isRecording, let recorder, let slip else { return nil }
        let file = recorder.url
        phase = .saving
        live?.saving()
        notices?.forgetPause()
        let errand = app?.beginErrand()
        close(recorder)
        defer { phase = .idle }
        do {
            let id = try await store(file, slip: slip)
            if isInFront() {
                UINotificationFeedbackGenerator().notificationOccurred(.success)
                // Now there is something to tell them later, when its text is ready.
                notices?.ask()
            }
            following = (id, nil)
            live?.writing(RecordingAttributes.Note(space: landedSpace(slip), id: id))
            app?.changed()
            Task {
                // One of the watch may have come meanwhile.
                await recoverInterrupted()
                await processPending()
                // Told to stop because the app left the screen, and there is still time.
                if let errand, following?.id == id, following?.hasText == nil, app?.hasTime(errand) == true { await processPending() }
                if following?.id == id {
                    live?.saved(hasText: following?.hasText == true)
                    following = nil
                }
                await live?.settled()
                if let errand { await app?.endErrand(errand) }
            }
            return id
        } catch {
            // The sound stays in the folder, and is tried again when the app is opened.
            keepStuck(file, slip, error)
            live?.kept()
            if !isInFront() { notices?.kept(slip.title) }
            Task {
                await live?.settled()
                if let errand { await app?.endErrand(errand) }
            }
            return nil
        }
    }

    /// The space `store` puts it in.
    private func landedSpace(_ slip: Slip) -> String { destination(slip)?.id ?? slip.space }

    private func destination(_ slip: Slip) -> SpaceRef? {
        guard let app else { return nil }
        // Its space may have been deleted since: then it goes to the one that is open.
        return app.spaces.first { $0.id == slip.space } ?? (slip.isFromWatch == true ? app.watchSpace : app.space)
    }

    /// Nothing records when the app starts: what the last one left on the Lock Screen is put right.
    /// True when it also left sound to save.
    func reconcile() -> Bool {
        guard phase == .idle else { return false }
        let waiting = Set(((try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)) ?? [])
            .filter { $0.pathExtension == "aac" }.map { $0.deletingPathExtension().lastPathComponent })
        live?.reconcile(waiting: waiting)
        return !waiting.isEmpty
    }

    /// What it said last is on the Lock Screen: for a button there, which waits for it.
    func shownOutside() async { await live?.told() }

    /// The person sees the app: what a notice said of a pause is on the screen.
    func cameToFront() { notices?.forgetPause() }

    /// The title of one the person gave no name.
    static func title(for kind: Kind) -> String {
        let when = Date.now.formatted(.dateTime.day().month().hour().minute())
        return kind == .meeting ? String(localized: "Meeting, \(when)") : String(localized: "Voice note, \(when)")
    }

    /// Stops and throws away what was recorded.
    func discard() {
        guard let recorder else { return }
        let file = recorder.url
        close(recorder)
        phase = .idle
        live?.remove()
        notices?.forgetPause()
        remove(file)
        Task {
            // One of the watch may have come meanwhile.
            await recoverInterrupted()
            await processPending()
        }
    }

    private func close(_ recorder: AVAudioRecorder) {
        meter?.cancel()
        recorder.delegate = nil
        recorder.stop()
        self.recorder = nil
        slip = nil
        levels = Array(repeating: 0, count: Self.bars)
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    private func remove(_ file: URL) {
        stuck.removeAll { $0.file == file }
        try? FileManager.default.removeItem(at: file)
        try? FileManager.default.removeItem(at: file.deletingPathExtension().appendingPathExtension("json"))
    }

    /// Writes a recording into its space as a node with its sound, still to be turned into text.
    func store(_ file: URL, slip: Slip) async throws -> Node.ID {
        guard let app, let space = destination(slip) else { throw StoreError.noContainer }
        let isOpen = space.id == app.space.id
        let store = isOpen ? app.store : app.library.store(for: space)
        let sound = (try? await AudioFiles.compact(file, under: Saver.maxFileSize)) ?? file
        defer { if sound != file { try? FileManager.default.removeItem(at: sound) } }
        // A name of its own in the note.
        let named = FileManager.default.temporaryDirectory.appending(path: "\(UUID().uuidString)/\(slip.kind == .meeting ? "meeting" : "voice-note").\(sound.pathExtension)")
        try FileManager.default.createDirectory(at: named.deletingLastPathComponent(), withIntermediateDirectories: true)
        try FileManager.default.copyItem(at: sound, to: named)
        defer { try? FileManager.default.removeItem(at: named.deletingLastPathComponent()) }
        let seconds = (try? await AVURLAsset(url: named).load(.duration).seconds) ?? 0
        let recording = NewRecording(
            kind: slip.kind == .meeting ? .meeting : .voiceMemo, title: slip.title,
            startedAt: slip.startedAt.unixMilliseconds,
            endedAt: slip.startedAt.addingTimeInterval(seconds.isFinite ? max(seconds, 0) : 0).unixMilliseconds,
            project: space.id == slip.space ? slip.project : nil, audio: [AudioInput(path: named.path(percentEncoded: false), track: .mixed)],
            // The same recording saved twice, after a crash, stays one.
            key: "knode-ios:\(file.deletingPathExtension().lastPathComponent)", app: nil,
            summaries: slip.kind == .meeting, original: nil
        )
        let author = store.author
        let id = try await store.run { try $0.createRecording(recording: recording, by: author).id }
        remove(file)
        if !isOpen {
            landed.insert(space.id)
            await store.release()
        }
        return id
    }

    /// Saves what a crash or a flat battery left behind, and what came from the watch.
    func recoverInterrupted() async {
        guard !recovering else { looksAgain = true; return }
        recovering = true
        defer { recovering = false }
        repeat {
            looksAgain = false
            await saveWaiting()
        } while looksAgain
    }

    private func saveWaiting() async {
        // What is being recorded now is in the same folder.
        guard phase == .idle else { return }
        let files = (try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)) ?? []
        for file in files where file.pathExtension == "aac" {
            // The person started to record meanwhile. The rest goes when that ends.
            guard phase == .idle else { return }
            let note = file.deletingPathExtension().appendingPathExtension("json")
            guard let data = try? Data(contentsOf: note), let slip = try? JSONDecoder().decode(Slip.self, from: data) else { continue }
            let name = file.deletingPathExtension().lastPathComponent
            do {
                let id = try await store(file, slip: slip)
                live?.recovered(name, RecordingAttributes.Note(space: landedSpace(slip), id: id))
                app?.changed()
                app?.toast = slip.isFromWatch == true
                    ? Toast(message: "Saved a recording from your Apple Watch") : Toast(message: "Saved the recording that was cut short")
            } catch {
                keepStuck(file, slip, error)
                live?.recovered(name, nil)
            }
        }
    }

    /// Says once that a recording is not in a space yet, and lists it until it is.
    private func keepStuck(_ file: URL, _ slip: Slip, _ error: any Error) {
        let isNew = !stuck.contains { $0.file == file }
        stuck.removeAll { $0.file == file }
        stuck.append(Stuck(file: file, title: slip.title, startedAt: slip.startedAt, reason: error.localizedDescription))
        if isNew {
            app?.error = String(localized: "“\(slip.title)” could not be saved into the space. The sound is safe on this device: open Record to share it, try again or delete it.") + "\n\n" + error.localizedDescription
        }
    }

    func delete(_ recording: Stuck) { remove(recording.file) }

    // MARK: The models for transcripts

    /// Downloads them, or goes on with it. What waits for a transcript is written once they are here.
    func getSpeechModels() {
        settings.speechModels = true
        guard prepareSpeechFolder() else { return }
        speech.download()
        guard waiting == nil else { return }
        waiting = Task {
            await speech.wait()
            guard !Task.isCancelled else { return }
            waiting = nil
            await processPending()
        }
    }

    /// Downloads the small models that tell voices apart, over any network: the person is told their
    /// size. A transcript waits for them.
    func getVoiceModels() {
        settings.voiceModels = true
        guard prepareSpeechFolder() else { return }
        speech.voices?.download()
    }

    func deleteVoiceModels() async {
        settings.voiceModels = false
        speech.voices?.cancel()
        await speech.voices?.wait()
        await pauseProcessing()
        do { try speech.voices?.remove() } catch { app?.show(error) }
        await processPending()
    }

    private func prepareSpeechFolder() -> Bool {
        do {
            try FileManager.default.createDirectory(at: speech.folder, withIntermediateDirectories: true)
            // They can always be downloaded again.
            var folder = speech.folder
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try folder.setResourceValues(values)
            return true
        } catch { app?.show(error); return false }
    }

    /// Goes on with a download the person asked for and iOS ended with the app.
    func resumeSpeechModels() {
        Task.detached(priority: .utility) { SpeechDraft.clean() }
        if settings.voiceModels, let voices = speech.voices, voices.state != .ready { getVoiceModels() }
        if settings.speechModels, speech.state != .ready { getSpeechModels() }
    }

    func stopSpeechModels() {
        settings.speechModels = false
        speech.cancel()
    }

    func setSpeechMobileData(_ allowed: Bool) {
        settings.speechMobileData = allowed
        speech.mobileData = allowed
        guard speech.isBusy else { return }
        // The download starts again, over the networks it may use now, and nothing is written before.
        waiting?.cancel()
        waiting = nil
        speech.cancel()
        Task {
            await speech.wait()
            if settings.speechModels { getSpeechModels() }
        }
    }

    func deleteSpeechModels() async {
        settings.speechModels = false
        await pauseProcessing()
        do { try speech.remove() } catch { app?.show(error) }
        await processPending()
    }

    // MARK: Text on this device

    private nonisolated static func writer(_ engine: RecordingEngine) -> Provenance {
        Provenance(kind: .system, actor: "recordings", session: nil, source: engine.id)
    }
    private nonisolated static let minutes = Provenance(kind: .system, actor: "recordings", session: nil, source: RecordingEngine.minutes.id)
    private nonisolated static let vision = Provenance(kind: .system, actor: "photos", session: nil, source: "apple-vision")

    /// Reads the photos and transcribes the recordings the space still waits for, one at a time.
    /// Where this device cannot, they stay pending: the Mac does it when they reach it.
    func processPending() async {
        // One that was told to stop may still be stopping: what it leaves is for this one, unless
        // everything was told to stop while it waited.
        let asked = pauses
        while let running = processing { await running.value }
        guard asked == pauses else { return }
        guard let app else { return }
        let store = app.store
        let watchSpace = app.watchSpace
        let task = Task {
            await process(store, app: app)
            // What the watch records may go to other spaces than the one that is open.
            for space in app.spaces where space.id != app.space.id && (landed.contains(space.id) || (space.id == watchSpace.id && app.watch.isPaired)) {
                guard !Task.isCancelled else { break }
                let other = app.library.store(for: space)
                await process(other, app: app)
                await other.release()
                if !Task.isCancelled { landed.remove(space.id) }
            }
            processing = nil
        }
        processing = task
        await task.value
    }

    /// Stops before the space is let go; it starts again when the app is back.
    func pauseProcessing() async {
        pauses += 1
        processing?.cancel()
        await processing?.value
    }

    private func process(_ store: SpaceStore, app: AppModel) async {
        for photo in (try? await store.run({ try $0.pendingPhotos() })) ?? [] {
            guard !Task.isCancelled else { return }
            await read(photo, store, app)
        }
        for recording in (try? await store.run({ try $0.pendingRecordings() })) ?? [] {
            // A meeting is written once, and well: it waits for the models under way.
            guard !Task.isCancelled, !speech.isBusy else { return }
            if recording.transcript == .pending {
                await transcribe(recording, store, app)
            }
        }
    }

    private func read(_ photo: Photo, _ store: SpaceStore, _ app: AppModel) async {
        do {
            guard let path = try await store.run({ try $0.attachmentPath(node: photo.id, name: photo.file) }) else { return }
            let draft = try await VisionPhotoReader().read(URL(filePath: path))
            let reading = PhotoReading(engine: "Apple Vision", text: draft.text, labels: draft.labels, description: draft.description, metadata: draft.metadata.core)
            _ = try await store.run { try $0.setPhotoReading(id: photo.id, reading: reading, by: Self.vision) }
            app.changed()
        } catch is CancellationError {
        } catch {
            let message = String(localized: "This device couldn't read the photo.")
            _ = try? await store.run { try $0.failPhoto(id: photo.id, error: message, by: Self.vision) }
        }
    }

    private func transcribe(_ recording: Recording, _ store: SpaceStore, _ app: AppModel) async {
        do {
            var tracks: [RecordedTrack] = []
            for attachment in try await store.attachments(of: recording.id) where recording.tracks.contains(where: { $0.name == attachment.name }) {
                if let file = try await store.file(of: attachment) { tracks.append(RecordedTrack(role: .mixed, url: file)) }
            }
            guard !tracks.isEmpty else { return }
            transcribing = (recording.id, 0)
            defer { transcribing = nil }
            let transcript = try await transcriber.transcribe(tracks, locale: recording.language.map(Locale.init(identifier:))) { value in
                Task { @MainActor in if self.transcribing?.id == recording.id { self.transcribing?.progress = value }
                    if self.following?.id == recording.id { self.live?.wrote(value) } }
            }
            let spoken = RecordingTranscript(
                language: transcript.locale, engine: transcript.engine.name,
                segments: transcript.segments.map {
                    KnodeCore.TranscriptSegment(startMs: Int64($0.startMs), endMs: Int64($0.endMs), speaker: $0.speaker ?? TranscriptSegment.unnamedSpeaker, text: $0.text)
                }
            )
            let done = try await store.run { try $0.setRecordingTranscript(id: recording.id, transcript: spoken, by: Self.writer(transcript.engine)) }
            app.changed()
            tell(recording, store, hasText: true)
            if done.summary == .pending { await summarise(done.id, transcript, store, app) }
        } catch is CancellationError {
        } catch TranscriptionError.unavailable, TranscriptionError.assetsUnavailable, TranscriptionError.unsupportedLocale, TranscriptionError.needsModel {
            // This device cannot now: another one may.
        } catch {
            let message = String(localized: "This device couldn't turn the recording into text.")
            _ = try? await store.run {
                try $0.failRecording(id: recording.id, stage: .transcript, state: .failed, error: message, by: Self.writer(.speech))
            }
            app.changed()
            tell(recording, store, hasText: false)
        }
    }

    /// What became of the text of a recording, for someone who is not looking at the app.
    private func tell(_ recording: Recording, _ store: SpaceStore, hasText: Bool) {
        if following?.id == recording.id { following?.hasText = hasText }
        guard !isInFront(), let space = app?.spaces.first(where: { $0.url == store.url }) else { return }
        notices?.text(of: recording.title, in: RecordingAttributes.Note(space: space.id, id: recording.id), isReady: hasText)
    }

    /// The minutes of a meeting, by Apple's on-device model. Where there is none they stay pending,
    /// for the Mac.
    private func summarise(_ id: Node.ID, _ transcript: Transcript, _ store: SpaceStore, _ app: AppModel) async {
        let summarizer = FoundationModelsSummarizer()
        guard await summarizer.availability(for: transcript) == .available,
              let minutes = try? await summarizer.summarize(transcript, progress: { _ in }) else { return }
        let summary = RecordingSummary(
            model: minutes.model, overview: minutes.overview, keyPoints: minutes.keyPoints, decisions: minutes.decisions,
            actionItems: minutes.actionItems.map { KnodeCore.ActionItem(task: $0.task, owner: $0.owner) }, openQuestions: minutes.openQuestions
        )
        _ = try? await store.run { try $0.setRecordingSummary(id: id, summary: summary, by: Self.minutes) }
        app.changed()
    }
}

extension RecordingModel: AVAudioRecorderDelegate {
    nonisolated func audioRecorderEncodeErrorDidOccur(_ recorder: AVAudioRecorder, error: (any Error)?) {
        Task { @MainActor in fail() }
    }

    nonisolated func audioRecorderDidFinishRecording(_ recorder: AVAudioRecorder, successfully: Bool) {
        // Only one the app did not ask for: stopping takes the delegate off first.
        Task { @MainActor in fail() }
    }
}

enum RecordingError: Error, LocalizedError {
    case noPermission, cannotRecord

    var errorDescription: String? {
        switch self {
        case .noPermission: String(localized: "Knode may not use the microphone. Allow it in Settings > Privacy & Security > Microphone.")
        case .cannotRecord: String(localized: "The microphone is in use by another app. Try again in a moment.")
        }
    }
}
