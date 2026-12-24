import BackgroundTasks
import os

/// Asks iOS for time to index notes while the device charges. When is up to iOS.
enum BackgroundIndexing {
    static let id = "md.knode.index"

    /// Before the app finishes launching, once.
    @MainActor
    static func register(run: @escaping @MainActor () async -> Void, stop: @escaping @MainActor () -> Void) {
        BGTaskScheduler.shared.register(forTaskWithIdentifier: id, using: .main) { task in
            nonisolated(unsafe) let task = task
            task.expirationHandler = { Task { @MainActor in stop() } }
            Task { @MainActor in
                await run()
                task.setTaskCompleted(success: true)
            }
        }
    }

    static func schedule() {
        let request = BGProcessingTaskRequest(identifier: id)
        request.requiresExternalPower = true
        do { try BGTaskScheduler.shared.submit(request) } catch {
            Logger(subsystem: "md.knode.Knode", category: "meaning").info("No background indexing: \(error.localizedDescription)")
        }
    }
}
