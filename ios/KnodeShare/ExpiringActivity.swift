import Foundation

/// Keeps the extension running until work on a space is done, even when the person leaves the app
/// it is shown in. If iOS runs out of patience the spaces are closed: an extension suspended with
/// one open is ended.
enum ExpiringActivity {
    @MainActor static func run<T: Sendable>(_ gate: SpaceGate, _ work: () async -> T) async -> T {
        let done = DispatchSemaphore(value: 0)
        ProcessInfo.processInfo.performExpiringActivity(withReason: "Saving into Knode") { expired in
            if expired {
                // The work goes on where it was when the extension is back in front.
                let closed = DispatchSemaphore(value: 0)
                Task { await gate.close(); closed.signal() }
                closed.wait()
            } else {
                done.wait()
            }
        }
        defer { done.signal() }
        return await work()
    }
}
