import Foundation
import Synchronization

/// Lets every call into the spaces of a library through, or holds them all while the app is
/// suspended.
///
/// iOS ends an app that is suspended with a lock on a file of its app group, and an open SQLite
/// connection holds one. So `close()` ends the calls already asked for, closes every space, and
/// makes the later ones wait for `open()`: a screen that reads its list again in the background
/// must not open the space behind the back of the app.
final class SpaceGate: Sendable {
    private struct Entry { weak var store: SpaceStore? }

    private struct State {
        var isClosed = false
        var waiting: [@Sendable () -> Void] = []
        var stores: [Entry] = []
    }

    private let state = Mutex(State())
    /// For work on files that belongs to no open store, such as making a space.
    private let files = DispatchQueue(label: "md.knode.files", qos: .userInitiated)

    var isClosed: Bool { state.withLock(\.isClosed) }

    func register(_ store: SpaceStore) {
        state.withLock { state in
            state.stores.removeAll { $0.store == nil }
            state.stores.append(Entry(store: store))
        }
    }

    /// Runs `work` on `queue`, now or once the gate opens. Asked for under the same lock `close()`
    /// takes, so nothing slips in after the spaces are closed.
    func pass(on queue: DispatchQueue, _ work: @escaping @Sendable () -> Void) {
        state.withLock { state in
            if state.isClosed { state.waiting.append { queue.async(execute: work) } } else { queue.async(execute: work) }
        }
    }

    /// Runs work on files that opens a space for a moment.
    func withFiles<T: Sendable>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { continuation in
            pass(on: files) { continuation.resume(with: Result(catching: work)) }
        }
    }

    /// Holds new calls and closes every space, once the calls already asked for are done.
    func close() async {
        let stores = state.withLock { state in
            state.isClosed = true
            return state.stores.compactMap(\.store)
        }
        for store in stores { await store.release() }
        await withCheckedContinuation { continuation in files.async { continuation.resume() } }
    }

    func open() {
        let waiting = state.withLock { state in
            state.isClosed = false
            defer { state.waiting = [] }
            return state.waiting
        }
        for start in waiting { start() }
    }
}
