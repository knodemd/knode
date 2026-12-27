import Foundation
import Observation
import os
import UIKit
import WatchConnectivity

/// Takes the recordings of the Apple Watch. Each one is put beside those of the iPhone that wait to
/// go into a space, and only then the watch is told that it can let it go.
///
/// The system starts the app in the background when one arrives, so this listens from the launch.
@MainActor
@Observable
final class WatchReceiver: NSObject {
    /// Whether an Apple Watch is paired, to show its settings.
    private(set) var isPaired = false
    /// Called when a recording is in the folder.
    @ObservationIgnored var arrived: (@MainActor () async -> Void)?
    /// Called when iOS is about to suspend the app before that ended.
    @ObservationIgnored var outOfTime: (@MainActor () async -> Void)?
    /// Called when a watch may need to hear where recordings go.
    @ObservationIgnored var asked: (@MainActor () async -> Void)?
    @ObservationIgnored private var session: WCSession?
    @ObservationIgnored private var sent: WatchLink.Destination?
    @ObservationIgnored private let mailbox: WatchMailbox

    init(mailbox: WatchMailbox = WatchMailbox()) { self.mailbox = mailbox }

    func listen() {
        // An iPad has no watch.
        guard session == nil, WCSession.isSupported() else { return }
        let session = WCSession.default
        self.session = session
        session.delegate = self
        session.activate()
    }

    func tell(_ destination: WatchLink.Destination) {
        guard let session, session.activationState == .activated, session.isWatchAppInstalled, destination != sent else { return }
        do {
            try session.updateApplicationContext(WatchLink.message(destination))
            sent = destination
        } catch {
            Logger(subsystem: "md.knode.Knode", category: "watch").info("The watch was not told where recordings go: \(error.localizedDescription)")
        }
    }

    /// Has the recording put into its space, asking iOS for the time it takes.
    private func takeIn() {
        let application = UIApplication.shared
        var task = UIBackgroundTaskIdentifier.invalid
        let end = { @MainActor in
            guard task != .invalid else { return }
            application.endBackgroundTask(task)
            task = .invalid
        }
        task = application.beginBackgroundTask(withName: "Recording of the watch") { [weak self] in
            Task { @MainActor in
                await self?.outOfTime?()
                end()
            }
        }
        Task {
            await arrived?()
            end()
        }
    }

    private func stateChanged() {
        isPaired = session?.isPaired ?? false
        // Another watch, or the app installed again, knows nothing yet.
        sent = nil
        Task { await asked?() }
    }
}

extension WatchReceiver: WCSessionDelegate {
    nonisolated func session(_ session: WCSession, activationDidCompleteWith state: WCSessionActivationState, error: (any Error)?) {
        Task { @MainActor in stateChanged() }
    }

    nonisolated func sessionWatchStateDidChange(_ session: WCSession) {
        Task { @MainActor in stateChanged() }
    }

    nonisolated func sessionDidBecomeInactive(_ session: WCSession) {}

    /// The person changed to another watch.
    nonisolated func sessionDidDeactivate(_ session: WCSession) { session.activate() }

    /// The system deletes the file when this returns, so it is taken here and now.
    nonisolated func session(_ session: WCSession, didReceive file: WCSessionFile) {
        guard let recording = WatchLink.read(WatchLink.Recording.self, from: file.metadata) else { return }
        do {
            let isNew = try mailbox.take(file.fileURL, recording)
            session.transferUserInfo(WatchLink.received(recording.id))
            // Before this returns: iOS may suspend the app right after, with a space open.
            if isNew { DispatchQueue.main.sync { MainActor.assumeIsolated { takeIn() } } }
        } catch {
            // Not answered: the watch keeps it and sends it again.
            Logger(subsystem: "md.knode.Knode", category: "watch").error("A recording of the watch could not be kept: \(error.localizedDescription)")
        }
    }
}

/// The folder recordings wait in, and which ones of the watch came already.
struct WatchMailbox: @unchecked Sendable {
    // `UserDefaults` is documented as safe to use from any thread.
    private let defaults: UserDefaults
    private let folder: URL
    private static let key = "watchReceived"
    private static let remembered = 500

    init(folder: URL = RecordingModel.folder, defaults: UserDefaults = .standard) {
        self.folder = folder
        self.defaults = defaults
    }

    /// Moves a recording into the folder. `false` when it came before: the watch sends it again
    /// when it did not hear the answer, and the person may have deleted its note since.
    func take(_ file: URL, _ recording: WatchLink.Recording) throws -> Bool {
        let id = recording.id.uuidString
        var known = defaults.stringArray(forKey: Self.key) ?? []
        guard !known.contains(id) else { return false }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let sound = folder.appending(path: "\(id).aac")
        // Left by a move that was cut short before it was remembered.
        try? FileManager.default.removeItem(at: sound)
        try FileManager.default.moveItem(at: file, to: sound)
        let slip = RecordingModel.Slip(
            kind: recording.kind == .meeting ? .meeting : .voiceNote, space: recording.space ?? "", project: recording.project,
            title: recording.title, startedAt: recording.startedAt, isFromWatch: true
        )
        // Last: a sound without it is not taken into a space.
        try JSONEncoder().encode(slip).write(to: folder.appending(path: "\(id).json"), options: .atomic)
        known.append(id)
        defaults.set(Array(known.suffix(Self.remembered)), forKey: Self.key)
        return true
    }
}
