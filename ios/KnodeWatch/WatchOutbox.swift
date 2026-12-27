import Foundation
import Observation
import WatchConnectivity

/// The recordings of this watch until the iPhone has them.
///
/// A recording is a sound and what goes beside it, in a folder. It stays until the iPhone answers
/// that it has it, so none is lost when the iPhone is far, off, or without room: the system sends
/// what waits when both meet, also with this app closed.
@MainActor
@Observable
final class WatchOutbox: NSObject {
    static let shared = WatchOutbox()

    struct Item: Identifiable, Equatable {
        var recording: WatchLink.Recording
        var id: UUID { recording.id }
    }

    /// The recordings that wait, newest first.
    private(set) var waiting: [Item] = []
    /// The last ones the iPhone has, newest first.
    private(set) var delivered: [WatchLink.Recording] = []
    private(set) var destination: WatchLink.Destination?
    /// The project chosen for what is recorded next.
    var project: String? { didSet { defaults.set(project, forKey: "project") } }

    @ObservationIgnored private let folder: URL
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private var session: WCSession?
    /// The one being recorded: not to be sent yet.
    @ObservationIgnored private var draft: UUID?
    private static let shown = 5

    init(folder: URL = .applicationSupportDirectory.appending(path: "Recordings", directoryHint: .isDirectory), defaults: UserDefaults = .standard) {
        self.folder = folder
        self.defaults = defaults
        super.init()
        project = defaults.string(forKey: "project")
        destination = defaults.data(forKey: "destination").flatMap { try? JSONDecoder().decode(WatchLink.Destination.self, from: $0) }
        delivered = defaults.data(forKey: "delivered").flatMap { try? JSONDecoder().decode([WatchLink.Recording].self, from: $0) } ?? []
        reload()
    }

    /// Starts talking with the iPhone.
    func open() {
        guard session == nil, WCSession.isSupported() else { return }
        let session = WCSession.default
        self.session = session
        session.delegate = self
        session.activate()
    }

    /// Stays awake until everything the system has for this app was heard.
    func listen() async {
        for _ in 0..<50 where session?.activationState != .activated || session?.hasContentPending == true {
            try? await Task.sleep(for: .milliseconds(100))
        }
    }

    // MARK: Recordings

    /// What a recording that starts now is called and where it goes.
    func draft(_ kind: WatchLink.Kind, at date: Date = .now) -> WatchLink.Recording {
        let when = date.formatted(.dateTime.day().month().hour().minute())
        let project = destination?.projects.contains { $0.id == project } == true ? project : nil
        return WatchLink.Recording(
            id: UUID(), kind: kind, title: kind == .meeting ? String(localized: "Meeting, \(when)") : String(localized: "Voice note, \(when)"),
            startedAt: date, space: destination?.space, project: project
        )
    }

    /// Makes room for a recording and returns where its sound goes.
    func prepare(_ recording: WatchLink.Recording) throws -> URL {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try JSONEncoder().encode(recording).write(to: slip(recording.id), options: .atomic)
        draft = recording.id
        return sound(recording.id)
    }

    /// The recording is whole: it goes to the iPhone.
    func send(_ id: UUID) {
        if draft == id { draft = nil }
        reload()
        sendWaiting()
    }

    func discard(_ id: UUID) {
        if draft == id { draft = nil }
        for transfer in session?.outstandingFileTransfers ?? [] where Self.recording(of: transfer)?.id == id { transfer.cancel() }
        remove(id)
        reload()
    }

    /// The iPhone has it.
    func received(_ id: UUID) {
        guard let item = waiting.first(where: { $0.id == id }) else { return }
        delivered = Array(([item.recording] + delivered).prefix(Self.shown))
        defaults.set(try? JSONEncoder().encode(delivered), forKey: "delivered")
        remove(id)
        reload()
    }

    func use(_ destination: WatchLink.Destination) {
        self.destination = destination
        defaults.set(try? JSONEncoder().encode(destination), forKey: "destination")
        if !destination.projects.contains(where: { $0.id == project }) { project = nil }
    }

    private func sound(_ id: UUID) -> URL { folder.appending(path: "\(id.uuidString).aac") }
    private func slip(_ id: UUID) -> URL { folder.appending(path: "\(id.uuidString).json") }

    private func remove(_ id: UUID) {
        try? FileManager.default.removeItem(at: sound(id))
        try? FileManager.default.removeItem(at: slip(id))
    }

    /// Reads the folder: also what was being recorded when the battery ended.
    private func reload() {
        let files = (try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)) ?? []
        waiting = files.filter { $0.pathExtension == "json" }
            .compactMap { file in
                guard let data = try? Data(contentsOf: file), let recording = try? JSONDecoder().decode(WatchLink.Recording.self, from: data),
                      recording.id != draft else { return nil }
                let size = (try? FileManager.default.attributesOfItem(atPath: sound(recording.id).path(percentEncoded: false))[.size] as? Int) ?? 0
                // It ended before anything was heard.
                guard size > 0 else { remove(recording.id); return nil }
                return Item(recording: recording)
            }
            .sorted { $0.recording.startedAt > $1.recording.startedAt }
    }

    // MARK: Sending

    /// The person opened the app: what the iPhone did not answer for goes again. It knows each one
    /// by its id.
    func sendAgain() {
        handedOver = []
        sendWaiting()
    }

    /// Sends what waits and is not on its way.
    private func sendWaiting() {
        guard let session, session.activationState == .activated else { return }
        let onTheWay = Set(session.outstandingFileTransfers.compactMap { Self.recording(of: $0)?.id })
        for item in waiting.reversed() where !onTheWay.contains(item.id) && !handedOver.contains(item.id) {
            session.transferFile(sound(item.id), metadata: WatchLink.message(item.recording))
        }
    }

    /// Handed over since the person last opened the app, waiting for the answer.
    @ObservationIgnored private var handedOver: Set<UUID> = []

    private nonisolated static func recording(of transfer: WCSessionFileTransfer) -> WatchLink.Recording? {
        WatchLink.read(WatchLink.Recording.self, from: transfer.file.metadata)
    }

    private func finished(_ id: UUID, failed: Bool) {
        guard failed else { handedOver.insert(id); return }
        // Such as an iPhone without room, or without Knode for now. Opening the app tries at once.
        retry?.cancel()
        retry = Task { [weak self] in
            try? await Task.sleep(for: .seconds(60))
            guard !Task.isCancelled else { return }
            self?.sendWaiting()
        }
    }

    @ObservationIgnored private var retry: Task<Void, Never>?
}

extension WatchOutbox: WCSessionDelegate {
    nonisolated func session(_ session: WCSession, activationDidCompleteWith state: WCSessionActivationState, error: (any Error)?) {
        let destination = WatchLink.read(WatchLink.Destination.self, from: session.receivedApplicationContext)
        Task { @MainActor in
            if let destination { use(destination) }
            sendWaiting()
        }
    }

    nonisolated func session(_ session: WCSession, didReceiveApplicationContext context: [String: Any]) {
        guard let destination = WatchLink.read(WatchLink.Destination.self, from: context) else { return }
        Task { @MainActor in use(destination) }
    }

    nonisolated func session(_ session: WCSession, didReceiveUserInfo info: [String: Any] = [:]) {
        guard let id = WatchLink.receivedID(in: info) else { return }
        Task { @MainActor in received(id) }
    }

    nonisolated func session(_ session: WCSession, didFinish transfer: WCSessionFileTransfer, error: (any Error)?) {
        guard let id = Self.recording(of: transfer)?.id else { return }
        let failed = error != nil
        Task { @MainActor in finished(id, failed: failed) }
    }

    nonisolated func sessionReachabilityDidChange(_ session: WCSession) {
        // Both are together: what failed goes again.
        guard session.isReachable else { return }
        Task { @MainActor in sendWaiting() }
    }
}
