import BackgroundTasks
import os

/// Where something long is.
struct ContinuedStep {
    var fraction: Double
    /// What it is at, for the person.
    var detail: String
    /// Changes while it advances, also when `fraction` cannot say so.
    var mark: UInt64
}

/// Work the person started that goes on with the device locked or another app in front. iOS shows
/// how far it is, and the person can stop it there.
@MainActor
protocol ContinuedWork: AnyObject {
    /// Whether iOS lets it go on: only then may the app leave the screen without stopping it.
    var isGranted: Bool { get }
    /// `mayStart`: asked when iOS says yes, which is too late once the app began to close for leaving.
    /// `stopped`: iOS takes the time back, or the person did. The app is ready to be suspended when it returns.
    func begin(title: String, mayStart: @escaping @MainActor () -> Bool, stopped: @escaping @MainActor () async -> Void)
    func tell(_ step: ContinuedStep)
    func finish(_ success: Bool)
}

/// The one of iOS 26 and later.
@MainActor
final class SystemContinuedWork: ContinuedWork {
    private static let steps: Int64 = 1000
    private static let log = Logger(subsystem: "md.knode.Knode", category: "sync")
    private var task: BGContinuedProcessingTask?
    private var id: String?
    private var title = ""
    private var mark: UInt64?
    var isGranted: Bool { task != nil }

    func begin(title: String, mayStart: @escaping @MainActor () -> Bool, stopped: @escaping @MainActor () async -> Void) {
        guard id == nil else { return }
        // One of its own each time: iOS takes no second handler for a name.
        let id = "\(Bundle.main.bundleIdentifier ?? "md.knode.Knode").bring.\(UUID().uuidString)"
        self.id = id
        self.title = title
        BGTaskScheduler.shared.register(forTaskWithIdentifier: id, using: .main) { [weak self] task in
            guard let task = task as? BGContinuedProcessingTask else { return task.setTaskCompleted(success: false) }
            nonisolated(unsafe) let given = task
            MainActor.assumeIsolated {
                // It ended before iOS began.
                guard let self, self.id == id else { return given.setTaskCompleted(success: true) }
                guard mayStart() else {
                    self.id = nil
                    return given.setTaskCompleted(success: false)
                }
                self.task = given
                given.progress.totalUnitCount = Self.steps
                given.expirationHandler = {
                    Task { @MainActor [weak self] in
                        guard let self, self.id == id else { return }
                        // From here on the app stops as it does without this.
                        self.task = nil
                        self.id = nil
                        await stopped()
                        given.setTaskCompleted(success: false)
                    }
                }
            }
        }
        let request = BGContinuedProcessingTaskRequest(identifier: id, title: title, subtitle: String(localized: "Starting…"))
        request.strategy = .fail
        do { try BGTaskScheduler.shared.submit(request) } catch {
            // A simulator, or a busy device: it goes on while the app is in front.
            self.id = nil
            Self.log.info("No work in the background: \(error.localizedDescription)")
        }
    }

    func tell(_ step: ContinuedStep) {
        guard let task else { return }
        let done = Int64((min(max(step.fraction, 0), 1) * Double(Self.steps)).rounded())
        let told = task.progress.completedUnitCount
        // iOS ends what does not advance: what does, and has nothing to show for it, moves a little.
        if done > told { task.progress.completedUnitCount = done } else if step.mark != mark, told < Self.steps - 1 { task.progress.completedUnitCount = told + 1 }
        mark = step.mark
        if task.subtitle != step.detail { task.updateTitle(title, subtitle: step.detail) }
    }

    func finish(_ success: Bool) {
        if success { task?.progress.completedUnitCount = Self.steps }
        task?.setTaskCompleted(success: success)
        task = nil
        id = nil
    }
}
