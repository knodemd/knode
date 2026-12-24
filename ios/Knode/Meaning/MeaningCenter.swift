import KnodeCore
import Observation
import UIKit

/// Search by meaning on this device: the model it needs, which the person downloads when they want
/// it, and the notes that wait to be indexed with it. Without it, search is by words.
@MainActor
@Observable
final class MeaningCenter {
    enum State: Equatable {
        case off
        case downloading
        /// The download waits for a network the person agreed to.
        case waitingForNetwork
        /// The person stopped the download.
        case stopped
        /// Everything arrived and is being checked.
        case preparing
        case on
        case failed(String)
    }

    /// Why no note is being indexed though some wait.
    enum Hold: Equatable { case lowPower, heat, memory, recording }

    private enum Life { case closed, open, background }

    /// Notes read at once.
    private nonisolated static let batchSize: UInt32 = 4
    /// How many batches in a row may store nothing: notes that change faster than they are read.
    private static let idleLimit = 3

    private(set) var state = State.off
    /// The bytes of the whole download, and those that are here.
    private(set) var size: Int64 = 0
    var arrived: Int64 { min(size, complete + partial.values.reduce(0, +)) }
    private(set) var hold: Hold?
    /// How far each space is indexed, as last seen.
    private(set) var indexes: [SpaceRef.ID: MeaningIndex] = [:]
    var isReady: Bool { core != nil }

    @ObservationIgnored weak var app: AppModel?
    /// How long to let a burst of changes settle before indexing.
    @ObservationIgnored var settle = Duration.seconds(2)
    /// How long to leave the memory alone after iOS asks for some.
    @ObservationIgnored var memoryRest = Duration.seconds(60)
    @ObservationIgnored var isLowPower: @MainActor () -> Bool = { ProcessInfo.processInfo.isLowPowerModeEnabled }

    private let library: SpaceLibrary
    private let fetcher: (any ModelFetching)?
    private var core: MeaningModel?
    private var complete: Int64 = 0
    private var partial: [String: Int64] = [:]
    @ObservationIgnored private var missing: [String: Int64] = [:]
    @ObservationIgnored private var life = Life.open
    @ObservationIgnored private var restsMemory = false
    @ObservationIgnored private var needsPass = false
    @ObservationIgnored private var work: Task<Void, Never>?
    @ObservationIgnored private var finishing: Task<Void, Never>?
    /// The batch being read, kept when it is stopped to go on from there.
    @ObservationIgnored private var batch: (space: SpaceRef.ID, notes: MeaningBatch)?
    @ObservationIgnored private var watching: [Task<Void, Never>] = []

    /// Reading notes gives way to everything else; a search is waited for.
    private let reading = DispatchQueue(label: "md.knode.meaning.reading", qos: .utility)
    private let asking = DispatchQueue(label: "md.knode.meaning.asking", qos: .userInitiated)

    init(library: SpaceLibrary, fetcher: (any ModelFetching)? = nil) {
        self.library = library
        self.fetcher = fetcher
        fetcher?.tell = { [weak self] in self?.told($0) }
        look()
        if library.settings.meaning, !isReady {
            if library.settings.meaningStopped { state = .stopped } else { download() }
        }
        watch()
    }

    deinit { watching.forEach { $0.cancel() } }

    private var models: String { library.models.path(percentEncoded: false) }

    /// Reads what there is of the model on disk, and opens it when it is complete.
    @discardableResult
    private func look() -> MeaningDownload {
        let found = meaningDownload(models: models)
        size = Int64(found.size)
        partial = [:]
        missing = Dictionary(uniqueKeysWithValues: found.missing.map { ($0.name, Int64($0.length)) })
        complete = size - missing.values.reduce(0, +)
        if library.settings.meaning, core == nil, let folder = found.folder, let model = try? MeaningModel.open(folder: folder) {
            core = model
            state = .on
        }
        return found
    }

    // MARK: The model

    var mobileData: Bool {
        get { access(keyPath: \.mobileData); return library.settings.meaningMobileData }
        set {
            withMutation(keyPath: \.mobileData) { library.settings.meaningMobileData = newValue }
            if state == .downloading || state == .waitingForNetwork { download() }
        }
    }

    func turnOn() {
        library.settings.meaning = true
        download()
    }

    /// Starts the download, or goes on with the pieces that are missing.
    func download() {
        guard library.settings.meaning, state != .preparing else { return }
        library.settings.meaningStopped = false
        do {
            try FileManager.default.createDirectory(at: library.models, withIntermediateDirectories: true)
            // It can always be downloaded again.
            var folder = library.models
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try folder.setResourceValues(values)
        } catch { state = .failed(error.localizedDescription); return }
        let found = look()
        if isReady { return wake() }
        guard !found.missing.isEmpty else { return finish() }
        let room = (try? library.models.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey]))?.volumeAvailableCapacityForImportantUsage
        if let room, room < size - complete {
            state = .failed(String(localized: "There is not enough room on this device for the search model."))
            return
        }
        state = .downloading
        fetcher?.fetch(found.missing, mobileData: mobileData)
    }

    func stopDownload() {
        library.settings.meaningStopped = true
        fetcher?.stop()
        look()
        state = .stopped
    }

    /// Turns it off and deletes the model. What is known of the notes stays in the spaces.
    func delete() async {
        library.settings.meaning = false
        library.settings.meaningStopped = false
        state = .off
        fetcher?.stop()
        batch?.notes.stop()
        await work?.value
        await finishing?.value
        batch = nil
        core?.unload()
        core = nil
        indexes = [:]
        let models = models
        do { try await Self.run(on: reading) { try deleteMeaningModel(models: models) } } catch { app?.show(error) }
        look()
    }

    private func told(_ event: ModelFetchEvent) {
        guard state == .downloading || state == .waitingForNetwork else { return }
        switch event {
        case .progress(let piece, let bytes): if missing[piece] != nil { partial[piece] = bytes }
        case .arrived(let piece):
            partial[piece] = nil
            complete += missing.removeValue(forKey: piece) ?? 0
            if missing.isEmpty { finish() }
        case .waiting(let waits): state = waits ? .waitingForNetwork : .downloading
        case .failed(let message):
            fetcher?.stop()
            look()
            state = .failed(message)
        }
    }

    private func finish() {
        state = .preparing
        let models = models
        finishing = Task {
            do {
                let done = try await Self.run(on: reading) { try finishMeaningDownload(models: models) }
                guard library.settings.meaning else { return }
                state = .downloading
                look()
                if done, isReady { wake() } else { download() }
            } catch {
                guard library.settings.meaning else { return }
                look()
                state = .failed(error.localizedDescription)
            }
        }
    }

    /// The system woke the app because the download ended.
    func finishDownloadInBackground() async {
        await fetcher?.finishEvents()
        // What was told is on its way to the main actor.
        await Task.yield()
        await finishing?.value
    }

    // MARK: Search

    /// Searches a space by words and by meaning. While the model loads, `early` gets what words find.
    func search(_ query: String, in store: SpaceStore, early: (MeaningResults) -> Void) async throws -> MeaningResults {
        guard let core, !restsMemory else { return try await store.search(query, meaning: nil) }
        if !core.isLoaded() {
            early(try await store.search(query, meaning: nil))
            try Task.checkCancellation()
        }
        let meaning = try? await Self.run(on: asking) { try core.query(text: query) }
        try Task.checkCancellation()
        return try await store.search(query, meaning: meaning)
    }

    // MARK: Indexing

    /// Notes may wait: they are indexed soon, if nothing speaks against it.
    func wake() {
        needsPass = true
        guard work == nil, mayWork else { return }
        work = Task { [weak self] in
            await self?.passes()
            self?.work = nil
            // Something may have changed while the last pass ended.
            if let self, needsPass, mayWork { wake() }
        }
    }

    private var mayWork: Bool {
        guard isReady, library.settings.meaning, life != .closed else { return false }
        hold = if restsMemory { .memory }
            else if isLowPower() { .lowPower }
            else if ProcessInfo.processInfo.thermalState.rawValue >= ProcessInfo.ThermalState.serious.rawValue { .heat }
            else if let phase = app?.recorder.phase, phase != .idle { .recording }
            else { nil }
        return hold == nil
    }

    private func passes() async {
        while needsPass, mayWork {
            if life == .open { try? await Task.sleep(for: settle) }
            needsPass = false
            guard let app, mayWork else { needsPass = true; return }
            // The space on screen first.
            let spaces = [app.space] + app.spaces.filter { $0.id != app.space.id }
            for space in spaces {
                let isOpen = space.id == app.space.id
                let store = isOpen ? app.store : library.store(for: space)
                do {
                    if try await !index(space, in: store) { needsPass = true }
                } catch {
                    // The space may be gone, or written by a newer Knode: search in it is by words.
                }
                if !isOpen { await store.release() }
                if needsPass, !mayWork { return }
            }
        }
    }

    /// Indexes the notes of a space that wait. Returns false when it had to stop before.
    private func index(_ space: SpaceRef, in store: SpaceStore) async throws -> Bool {
        guard let core else { return true }
        var idle = 0
        indexes[space.id] = try await store.run { try $0.meaningIndex(model: core) }
        while mayWork {
            if batch?.space != space.id {
                guard let next = try await store.run({ try $0.meaningBatch(model: core, size: Self.batchSize) }) else { return true }
                batch = (space.id, next)
            }
            guard let notes = batch?.notes else { return true }
            guard mayWork else { return false }
            notes.resume()
            let isRead: Bool
            do { isRead = try await Self.run(on: reading) { try notes.embed(model: core) } } catch { batch = nil; throw error }
            // Stopped: the batch waits, half read, with no file open.
            guard isRead else { return false }
            batch = nil
            let stored = try await store.run { try $0.storeMeaning(batch: notes) }
            indexes[space.id] = try await store.run { try $0.meaningIndex(model: core) }
            idle = stored == 0 ? idle + 1 : 0
            if idle >= Self.idleLimit { return true }
        }
        return false
    }

    // MARK: Life of the app

    func becomeActive() {
        life = .open
        wake()
    }

    /// The app leaves the screen: reading stops within a fraction of a second and the model goes.
    func leave() async {
        life = .closed
        batch?.notes.stop()
        await work?.value
        core?.unload()
    }

    /// iOS gives time while the device charges. Returns when every note is indexed or it is stopped.
    func indexInBackground() async {
        guard life == .closed else { return }
        life = .background
        wake()
        while let work { await work.value }
        if life == .background { await leave() }
    }

    /// The time iOS gave is over.
    func stopIndexing() {
        guard life == .background else { return }
        life = .closed
        batch?.notes.stop()
    }

    private func rest() {
        guard isReady else { return }
        restsMemory = true
        hold = .memory
        batch?.notes.stop()
        core?.unload()
        Task { [weak self, memoryRest] in
            try? await Task.sleep(for: memoryRest)
            self?.restsMemory = false
            self?.hold = nil
            self?.wake()
        }
    }

    private func watch() {
        func on(_ name: Notification.Name, _ act: @escaping @MainActor (MeaningCenter) -> Void) {
            watching.append(Task { [weak self] in
                for await _ in NotificationCenter.default.notifications(named: name).map({ _ in () }) {
                    guard let self else { return }
                    act(self)
                }
            })
        }
        on(UIApplication.didReceiveMemoryWarningNotification) { $0.rest() }
        let changed: @MainActor (MeaningCenter) -> Void = { center in
            if center.mayWork { center.wake() } else { center.batch?.notes.stop() }
        }
        on(.NSProcessInfoPowerStateDidChange, changed)
        on(ProcessInfo.thermalStateDidChangeNotification, changed)
    }

    private static func run<T: Sendable>(on queue: DispatchQueue, _ work: @escaping @Sendable () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { continuation in
            queue.async {
                do { continuation.resume(returning: try work()) } catch let error as KnodeError {
                    continuation.resume(throwing: StoreError(error))
                } catch { continuation.resume(throwing: error) }
            }
        }
    }
}
