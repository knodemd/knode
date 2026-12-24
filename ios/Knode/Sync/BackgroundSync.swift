import BackgroundTasks
import os

/// Asks iOS for a moment now and then to sync with the app closed. When is up to iOS.
enum BackgroundSync {
    static let id = "md.knode.sync"

    static func schedule() {
        let request = BGAppRefreshTaskRequest(identifier: id)
        request.earliestBeginDate = Date(timeIntervalSinceNow: 30 * 60)
        do { try BGTaskScheduler.shared.submit(request) } catch {
            // Turned off by the person, or in a simulator: the app syncs when it opens.
            Logger(subsystem: "md.knode.Knode", category: "sync").info("No background sync: \(error.localizedDescription)")
        }
    }
}
