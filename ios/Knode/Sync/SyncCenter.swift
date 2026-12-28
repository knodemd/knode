import Foundation
import KnodeCloudMirror
import KnodeCore
import Observation
import UIKit

/// Sync on this device: the person's iCloud and the servers they use, which space goes through
/// which, and how each one stands. There is no service on iOS, so this decides when to sync: when
/// the app opens or comes back, soon after a change here, when a server or iCloud says there is
/// news, and now and then in the background.
///
/// Every call to the core waits for a network, so they run on queues of their own. What opens a
/// space goes through a `SpaceStore` only sync uses, and so through the `SpaceGate`: the screens
/// never wait for a server, and the space is closed before iOS suspends the app.
@MainActor
@Observable
final class SyncCenter {
    private(set) var carriers: [SyncCarrierInfo]
    /// What keeps every space of a carrier from syncing.
    private(set) var problems: [SyncCarrierInfo.ID: SyncProblem] = [:]
    /// The spaces each carrier has for the person, as it last said.
    private(set) var carried: [SyncCarrierInfo.ID: [CarriedSpace]] = [:]
    /// What the last round of each space said.
    private(set) var reports: [SpaceRef.ID: SyncReport] = [:]
    /// What others compare before they let this person in. One for every server.
    private(set) var myCode: String?
    /// How far the download of each space is, while a round brings more than a moment's worth.
    private(set) var progress: [SpaceRef.ID: SyncProgress] = [:]
    private(set) var mirrorState = MirrorState.off
    private var book: SyncBook { didSet { if book != oldValue { try? book.write(bookFile) } } }
    private var failures: [SpaceRef.ID: SyncProblem] = [:]
    private var running: Set<SpaceRef.ID> = []
    private var unsent: Set<SpaceRef.ID> = []

    /// Changes of another device reached a space, or what the person may do in it changed.
    @ObservationIgnored var didChange: (@MainActor (SpaceRef.ID) -> Void)?

    /// How often the core is asked how far a round is, and how many bytes are worth a bar.
    static var look = Duration.milliseconds(250)
    private static let worthABar: UInt64 = 64 * 1024

    @ObservationIgnored private let library: SpaceLibrary
    @ObservationIgnored private let services: SyncServices
    @ObservationIgnored private let folder: URL
    @ObservationIgnored private var clients: [SyncCarrierInfo.ID: any KnodeSyncProtocol] = [:]
    /// When `tidy()` last ran.
    @ObservationIgnored private var tidied: Date?
    @ObservationIgnored private var lanes: [SpaceRef.ID: SpaceStore] = [:]
    @ObservationIgnored private var rounds: [SpaceRef.ID: Task<Void, Never>] = [:]
    @ObservationIgnored private var again: Set<SpaceRef.ID> = []
    /// Whether a round left something for iCloud. Not read from the last report: another round may
    /// have come after, with nothing to send.
    @ObservationIgnored private var leftForICloud = false
    @ObservationIgnored private var soon: Task<Void, Never>?
    @ObservationIgnored private var listeners: [SyncCarrierInfo.ID: Task<Void, Never>] = [:]
    @ObservationIgnored private var watching: Task<Void, Never>?
    @ObservationIgnored private var mirror: CloudMirror?
    @ObservationIgnored private var settled: Date?
    @ObservationIgnored private var isActive = false
    /// Calls to servers that open no space. Each may wait for a minute, so never on the threads
    /// Swift shares.
    private nonisolated static let calls = DispatchQueue(label: "md.knode.sync", qos: .userInitiated, attributes: .concurrent)

    /// How long after a change here it is sent: what follows at once goes with it.
    static var pause = Duration.seconds(2)

    init(library: SpaceLibrary, services: SyncServices = SyncServices()) {
        self.library = library
        self.services = services
        folder = library.sync
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        // Another phone made from a backup of this one must not go on as if it was this one.
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        var here = folder
        try? here.setResourceValues(values)
        book = SyncBook.read(folder.appending(path: "sync.json"))
        carriers = []
        carriers = book.carriers
    }

    private var bookFile: URL { folder.appending(path: "sync.json") }

    // MARK: What the screens read

    func continuedWork() -> any ContinuedWork { services.continuedWork() }
    var isOn: Bool { !carriers.isEmpty }
    var hasICloud: Bool { services.sharedPhrase != nil }
    var iCloud: SyncCarrierInfo? { carriers.first { $0.kind == .iCloud } }
    var servers: [SyncCarrierInfo] { carriers.filter(\.isServer) }

    func carrier(of space: SpaceRef.ID) -> SyncCarrierInfo? {
        guard let id = book.spaces[space]?.carrier else { return nil }
        return carriers.first { $0.id == id }
    }

    func role(in space: SpaceRef.ID) -> Role? { book.spaces[space]?.role }
    func canWrite(in space: SpaceRef.ID) -> Bool { role(in: space) != .reader }
    /// Whether other people may have written in it.
    func isShared(_ space: SpaceRef.ID) -> Bool { carrier(of: space)?.isServer == true }

    func status(of space: SpaceRef.ID) -> SyncStatus {
        guard let entry = book.spaces[space], let carrier = carrier(of: space) else { return .localOnly }
        if let over = entry.over { return .over(deleted: over == "space_deleted") }
        if let problem = problems[carrier.id] { return problem.isOffline ? .offline(waiting: unsent.contains(space)) : .needsAttention(problem) }
        if !carrier.isServer, let problem = mirrorProblem { return problem.isOffline ? .offline(waiting: unsent.contains(space)) : .needsAttention(problem) }
        if running.contains(space) { return .syncing }
        if let problem = failures[space] { return problem.isOffline ? .offline(waiting: unsent.contains(space)) : .needsAttention(problem) }
        guard let report = reports[space] else { return entry.syncedAt.map { .upToDate(since: $0) } ?? .waiting }
        if report.waiting > 0 || report.missing > 0 || report.lost > 0 || !report.refused.isEmpty || !report.keysMissing.isEmpty { return .incomplete }
        return .upToDate(since: entry.syncedAt ?? .now)
    }

    /// What stops iCloud, if something does.
    var mirrorProblem: SyncProblem? {
        switch mirrorState {
        case .offline: SyncProblem("offline")
        case .noAccount: SyncProblem("no_account")
        case .quotaFull: SyncProblem("icloud_full")
        case .needsAttention(.otherAccount): SyncProblem("other_account", String(localized: "This device is signed in to another iCloud account now. Knode has stopped, so your notes don't go there unless you say so"))
        case .needsAttention(.erased): SyncProblem("erased", String(localized: "What Knode had in iCloud was deleted. Your notes are still on this device. Knode has stopped until you say what to do"))
        case .needsAttention(.folder(let why)), .needsAttention(.refused(_, let why)): SyncProblem("icloud", why)
        case .off, .idle, .syncing: nil
        }
    }

    /// Whether iCloud waits for the person's yes to go on: see `startICloudAgain()`.
    var iCloudAsks: Bool { mirrorState == .needsAttention(.otherAccount) || mirrorState == .needsAttention(.erased) }

    /// A space the person has elsewhere and not here.
    struct Offer: Identifiable, Hashable { var space: CarriedSpace; var carrier: SyncCarrierInfo; var id: String { carrier.id + space.id } }

    /// Spaces to bring here, those that wait for someone to let the person in, and those where
    /// they were told no.
    var offers: [Offer] {
        carriers.flatMap { carrier in
            (carried[carrier.id] ?? []).filter { book.spaces[$0.id] == nil }.map { Offer(space: $0, carrier: carrier) }
        }
    }

    // MARK: Life of the app

    /// The app is in front: everything syncs, and goes on listening until `leave()`.
    func becomeActive() async {
        isActive = true
        await tidy()
        guard isOn else { return }
        for carrier in carriers { client(carrier.id)?.pause(paused: false) }
        await startMirror()
        for carrier in carriers {
            listen(to: carrier)
            await refresh(carrier.id)
        }
        await syncAll()
    }

    /// Once a day: counts the days of what waits to be erased. The first time, it also lets go of a
    /// sync this device keeps no record of, as in a space that came from the backup of another
    /// iPhone: it would stay closed to changes if the person could only read it there.
    private func tidy() async {
        guard tidied.map({ Date.now.timeIntervalSince($0) > 86_400 }) ?? true else { return }
        let isFirst = tidied == nil
        tidied = .now
        for space in library.spaces() {
            let isLost = isFirst && book.spaces[space.id] == nil
            try? await inLane(space.id) { space in
                if isLost { try space.stopSync() }
                try space.freeExpired()
            }
        }
    }

    /// Whether everything in the space is also somewhere else, as far as this device knows.
    func isElsewhere(_ space: SpaceRef.ID) async -> Bool {
        guard case .upToDate = status(of: space), !unsent.contains(space), let entry = book.spaces[space], let client = client(entry.carrier) else { return false }
        return await (try? inLane(space) { try !client.hasChanges(space: $0) }) ?? false
    }

    /// The app leaves the screen: what was just written is sent, for a few seconds at most, and
    /// then nothing here holds a space any more. `finishLeaving()` comes after the spaces close.
    func leave() async {
        isActive = false
        for listener in listeners.values { listener.cancel() }
        listeners = [:]
        if soon != nil {
            soon?.cancel()
            soon = nil
            let waiting = unsent
            await limited(to: .seconds(8)) { [weak self] in for id in waiting { await self?.sync(id) } }
        }
        guard !isActive else { return }
        stopTalking()
        watching?.cancel()
        watching = nil
    }

    /// With every space closed, iCloud gets what the last rounds left for it, while iOS allows it.
    func finishLeaving() async {
        guard !isActive, let mirror else { return }
        await mirror.syncNow()
        if !isActive { await mirror.stop() }
    }

    /// Ends the calls to servers now: time is up.
    func stopTalking() { for client in clients.values { client.pause(paused: true) } }

    /// One round of everything while the app is not on screen, with a limit iOS accepts.
    func syncInBackground() async {
        guard isOn, !isActive else { return }
        for carrier in carriers { client(carrier.id)?.pause(paused: false) }
        await startMirror()
        await limited(to: .seconds(20)) { [weak self] in await self?.syncAll() }
        if !isActive {
            stopTalking()
            watching?.cancel()
            watching = nil
        }
    }

    private func limited(to time: Duration, _ work: @escaping @MainActor () async -> Void) async {
        let limit = Task { [weak self] in
            try? await Task.sleep(for: time)
            if !Task.isCancelled, self?.isActive == false { self?.stopTalking() }
        }
        await work()
        limit.cancel()
    }

    /// The app wrote to a space.
    func localChange(in space: SpaceRef.ID) {
        guard book.spaces[space] != nil, book.spaces[space]?.over == nil else { return }
        unsent.insert(space)
        guard soon == nil, isActive else { return }
        soon = Task { [weak self] in
            try? await Task.sleep(for: Self.pause)
            guard !Task.isCancelled, let self else { return }
            soon = nil
            for id in unsent { await sync(id) }
        }
    }

    // MARK: Rounds

    func syncAll(through carrier: SyncCarrierInfo.ID? = nil) async {
        // iCloud first, once: what it brings is for every space.
        let throughICloud = carriers.contains { $0.kind == .iCloud && (carrier ?? $0.id) == $0.id }
        if throughICloud { await mirror?.syncNow() }
        let current = library.settings.currentSpace
        let ids = book.spaces.filter { carrier == nil || $0.value.carrier == carrier }.keys
        for id in ids.sorted(by: { ($0 == current ? 0 : 1, $0) < ($1 == current ? 0 : 1, $1) }) { await sync(id) }
        if throughICloud, leftForICloud {
            leftForICloud = false
            await mirror?.syncNow()
        }
    }

    /// One round of a space, or one more after the one that runs.
    func sync(_ space: SpaceRef.ID) async {
        if let round = rounds[space] {
            again.insert(space)
            return await round.value
        }
        let task = Task {
            repeat {
                again.remove(space)
                await round(space)
            } while again.contains(space)
            rounds[space] = nil
        }
        rounds[space] = task
        await task.value
    }

    private func round(_ id: SpaceRef.ID) async {
        guard let entry = book.spaces[id], entry.over == nil, let client = client(entry.carrier) else { return }
        // Deleted from this device: nothing is left to sync.
        guard library.spaces().contains(where: { $0.id == id }) else { return forget(id) }
        running.insert(id)
        let meter = follow(id, client)
        defer {
            running.remove(id)
            meter.cancel()
            progress[id] = nil
        }
        unsent.remove(id)
        do {
            let (report, icon) = try await inLane(id) { space in
                let report = try client.sync(space: space)
                return (report, try space.setting(key: "space.icon"))
            }
            // The person stopped it meanwhile.
            guard book.spaces[id] != nil else { return }
            let role = Role(rawValue: report.role)
            let couldWrite = canWrite(in: id)
            book.spaces[id]?.role = role
            book.spaces[id]?.syncedAt = .now
            if couldWrite != canWrite(in: id) { noteReadOnly() }
            reports[id] = report
            failures[id] = nil
            if problems[entry.carrier]?.isOffline == true { problems[entry.carrier] = nil }
            if library.settings.icons[id] != icon { library.settings.icons[id] = icon }
            if report.changed || report.teamChanged || couldWrite != canWrite(in: id) || !report.keptNotes.isEmpty { didChange?(id) }
            if book.linked?.isEmpty == false { await endLinksOfErased(in: id) }
            if carrier(of: id)?.kind == .iCloud {
                if report.sent + report.filesSent > 0 { leftForICloud = true }
                await mirror?.folderChanged()
            }
        } catch {
            guard book.spaces[id] != nil else { return }
            let problem = SyncProblem(error)
            if problem.isOffline { unsent.insert(id) }
            if problem.isOver {
                // Out of the hands of the server: the copy is the person's to change. Before it is
                // said, so nobody writes in a space the core still keeps closed.
                _ = try? await inLane(id) { try client.remove(space: $0) }
                guard book.spaces[id] != nil else { return }
                book.spaces[id]?.over = problem.code
                book.spaces[id]?.role = nil
                reports[id] = nil
                noteReadOnly()
                didChange?(id)
            } else if problem.isOfCarrier {
                problems[entry.carrier] = problem
            } else {
                failures[id] = problem
            }
        }
    }

    /// Asks the core how far a round is, now and then. A short one ends before.
    private func follow(_ id: SpaceRef.ID, _ client: any KnodeSyncProtocol) -> Task<Void, Never> {
        Task { [weak self] in
            while true {
                try? await Task.sleep(for: Self.look)
                guard !Task.isCancelled, let self else { return }
                let now = client.progress(space: id).flatMap { $0.expected >= Self.worthABar ? $0 : nil }
                if progress[id] != now { progress[id] = now }
            }
        }
    }

    /// The share sheet asks for the spaces it may write in with the app closed.
    private func noteReadOnly() {
        library.settings.readOnlySpaces = Set(book.spaces.filter { $0.value.role == .reader }.keys)
    }

    /// The person was told of the copies, in Recently Deleted, of notes erased on another device.
    func keptSeen(_ notes: [KeptNote], in id: SpaceRef.ID) async throws {
        guard let entry = book.spaces[id], let client = client(entry.carrier) else { return }
        try await inLane(id) { try client.keptNotesSeen(space: $0, ids: notes.map(\.id)) }
        reports[id]?.keptNotes.removeAll { note in notes.contains { $0.id == note.id } }
    }

    /// Runs work with a space open for sync only, and closes it.
    private func inLane<T: Sendable>(_ id: SpaceRef.ID, _ work: @escaping @Sendable (KnodeSpace) throws -> T) async throws -> T {
        guard let ref = library.spaces().first(where: { $0.id == id }) else { throw StoreError.notFound }
        let lane = lanes[id].flatMap { $0.url == ref.url ? $0 : nil } ?? library.store(for: ref)
        lanes[id] = lane
        do {
            let done = try await lane.run(work)
            await lane.release()
            return done
        } catch {
            await lane.release()
            throw error is StoreError ? SyncProblem(error) : error
        }
    }

    /// Runs a call that opens no space.
    private nonisolated static func call<T: Sendable>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { continuation in
            calls.async {
                do { continuation.resume(returning: try work()) } catch let error as KnodeError {
                    continuation.resume(throwing: SyncProblem(StoreError(error)))
                } catch { continuation.resume(throwing: SyncProblem(error)) }
            }
        }
    }

    // MARK: News

    private func listen(to carrier: SyncCarrierInfo) {
        guard carrier.isServer, isActive, listeners[carrier.id] == nil, let client = client(carrier.id) else { return }
        listeners[carrier.id] = Task { [weak self] in
            var wait = 1
            while !Task.isCancelled {
                do {
                    let news = try await Self.call { try client.listen(seconds: 25) }
                    guard !Task.isCancelled, let self else { return }
                    let wasAway = problems[carrier.id]?.isOffline == true
                    if wasAway { problems[carrier.id] = nil }
                    wait = 1
                    if news || wasAway {
                        await refresh(carrier.id)
                        await syncAll(through: carrier.id)
                    }
                } catch {
                    guard !Task.isCancelled, let self else { return }
                    let problem = SyncProblem(error)
                    problems[carrier.id] = problem
                    // Nothing but the person can put the others right.
                    guard problem.isOffline else { listeners[carrier.id] = nil; return }
                    try? await Task.sleep(for: .seconds(wait))
                    wait = min(wait * 2, 60)
                }
            }
        }
    }

    /// Asks a carrier for the spaces of the person: a new one, or one that let them in.
    func refresh(_ carrier: SyncCarrierInfo.ID) async {
        guard let client = client(carrier) else { return }
        do {
            if myCode == nil { myCode = try await Self.call { client.code() } }
            carried[carrier] = try await Self.call { try client.spaces() }
            problems[carrier] = nil
        } catch {
            let problem = SyncProblem(error)
            if problem.isOffline || problem.isOfCarrier { problems[carrier] = problem }
        }
    }

    // MARK: iCloud

    private var mirrorFolder: URL { folder.appending(path: "iCloud", directoryHint: .isDirectory) }

    private func startMirror() async {
        guard let carrier = iCloud else { return }
        if mirror == nil { mirror = services.mirror(mirrorFolder.appending(path: "folder"), mirrorFolder.appending(path: "state")) }
        guard let mirror else { problems[carrier.id] = SyncProblem("no_icloud"); return }
        do { try await mirror.start() } catch { problems[carrier.id] = SyncProblem("icloud", error.localizedDescription) }
        guard watching == nil else { return }
        watching = Task { [weak self] in
            var brought = false
            for await state in await mirror.states() {
                guard let self, !Task.isCancelled else { return }
                mirrorState = state
                if case .syncing(_, let bringing) = state, bringing > 0 { brought = true }
                // What another device sent is whole now: the core reads it.
                if case .idle(let since) = state, since != settled || brought {
                    settled = since
                    brought = false
                    await refresh(carrier.id)
                    for (id, entry) in book.spaces where entry.carrier == carrier.id { await sync(id) }
                }
            }
        }
    }

    /// The person said yes: this device copies its notes to the iCloud account of now.
    func startICloudAgain() async throws {
        do { try await mirror?.startAgain() } catch { throw SyncProblem("icloud", error.localizedDescription) }
        await syncAll(through: iCloud?.id)
    }

    // MARK: Setting up

    /// The words that open everything, once there are any.
    var phrase: String? { (try? services.secrets.read("phrase")) ?? nil }

    /// Whether the person's other devices left a phrase in iCloud Keychain and this one has not
    /// joined them.
    var canJoinICloud: Bool { iCloud == nil && phrase == nil && ((try? services.sharedPhrase?.phrase()) ?? nil) != nil }

    /// Uses the person's iCloud. The recovery phrase is made now if there is none, and iCloud
    /// Keychain keeps it.
    func setUpICloud(typed: String? = nil) async throws {
        if iCloud != nil { return }
        guard let shared = services.sharedPhrase else { throw SyncProblem("no_icloud") }
        let elsewhere = try? shared.phrase()
        if let phrase, let elsewhere, phrase != elsewhere { throw SyncProblem("other_phrase") }
        let words = phrase ?? elsewhere ?? typed.map(Self.tidy) ?? services.newPhrase()
        // Reading it here says at once if the words are wrong.
        try check(words)
        do { try shared.save(words) } catch PhraseKeychain.Failure.another { throw SyncProblem("other_phrase") } catch {
            throw SyncProblem("keychain", String(localized: "iCloud Keychain doesn't answer. Turn it on in the Settings app, under your name, and try again"))
        }
        try services.secrets.write(words, as: "phrase")
        let carrier = SyncCarrierInfo(id: UUID().uuidString, kind: .iCloud)
        keep(carrier)
        await startMirror()
        await mirror?.syncNow()
        await refresh(carrier.id)
    }

    /// Uses a Knode server. An account of this phrase there is used as it is; without one, it is
    /// opened with `name` and, where the server asks for it, `code`. Returns whether the recovery
    /// phrase was made now, to show it.
    @discardableResult
    func setUpServer(_ address: String, name: String, code: String? = nil, typed: String? = nil) async throws -> Bool {
        let url = Self.address(address)
        guard !carriers.contains(where: { $0.address.map(Self.address) == url }) else { throw SyncProblem("carrier_exists") }
        let shared = (try? services.sharedPhrase?.phrase()) ?? nil
        let typed = typed.map(Self.tidy)
        if let typed, let phrase, typed != phrase { throw SyncProblem("other_phrase") }
        let isFirst = phrase == nil
        if isFirst, typed == nil, shared == nil { book.phraseUnseen = true }
        let words = phrase ?? typed ?? shared ?? services.newPhrase()
        let device = services.newDevice()
        let (server, notes, deviceName) = (services.server, notes, UIDevice.current.name)
        let client = try await Self.call { try server(words, notes, url, device, deviceName) }
        // Kept before the account is opened: a phrase that opened one is never lost.
        try services.secrets.write(words, as: "phrase")
        let code = code?.trimmingCharacters(in: .whitespacesAndNewlines)
        do {
            try await Self.call {
                do { _ = try client.myName() } catch KnodeError.Sync(let why, _) where why == "unknown_account" && typed == nil {
                    try client.register(name: name, invite: code?.isEmpty == false ? code : nil)
                }
            }
        } catch {
            // Without an answer the account may be open, so its phrase stays for the next try.
            // One that was here before this try is not this try's to forget.
            if isFirst, !isOn, !SyncProblem(error).isOffline { forgetPhrase() }
            throw error
        }
        let carrier = SyncCarrierInfo(id: UUID().uuidString, kind: .server(url))
        try services.secrets.write(device, as: "device-\(carrier.id)")
        clients[carrier.id] = client
        keep(carrier)
        listen(to: carrier)
        await refresh(carrier.id)
        return book.phraseUnseen
    }

    // MARK: Connecting with the code of another device

    /// What a code says, asking nobody.
    func readCode(_ code: String) throws -> DeviceCode {
        do { return try services.readCode(code) } catch let error as KnodeError { throw SyncProblem(StoreError(error)) }
    }

    /// Asks to come in. The code of another person is refused before anything is asked.
    func askToConnect(_ code: String) async throws -> any DeviceConnectionProtocol {
        let (connect, name, phrase) = (services.connect, UIDevice.current.name, phrase)
        return try await Self.call { try connect(code, name, phrase) }
    }

    /// Waits until the person says yes on the other device, or no, or `cancel()`.
    func answer(to connection: any DeviceConnectionProtocol) async throws -> ConnectedPerson {
        try await Self.call { try connection.wait() }
    }

    /// Whether this device is of that person already.
    func isMe(_ person: ConnectedPerson) -> Bool { phrase == Self.tidy(person.phrase) }

    /// Uses the server of the person who let this device in, as them. Their account is there
    /// already, and they have the phrase on the other device, so nobody is asked to keep it.
    func join(_ person: ConnectedPerson) async throws -> SyncCarrierInfo {
        if phrase != nil, !isMe(person) { throw SyncProblem("devices_other_account") }
        if let carrier = server(at: person.server) {
            try await comeBack(to: carrier, as: person)
        } else {
            try await setUpServer(person.server, name: person.name, typed: person.phrase)
        }
        book.phraseUnseen = false
        guard let carrier = server(at: person.server) else { throw SyncProblem("offline") }
        return carrier
    }

    /// A server this device uses already. If it was signed out there, it comes in as a new device,
    /// and its spaces go on.
    private func comeBack(to carrier: SyncCarrierInfo, as person: ConnectedPerson) async throws {
        if let client = client(carrier.id) {
            do {
                _ = try await Self.call { try client.myName() }
                problems[carrier.id] = nil
                listen(to: carrier)
                return await refresh(carrier.id)
            } catch { guard SyncProblem(error).code == "signed_out" else { throw error } }
        }
        let (server, words, device, notes, name) = (services.server, Self.tidy(person.phrase), services.newDevice(), notes, UIDevice.current.name)
        let client = try await Self.call {
            let client = try server(words, notes, person.server, device, name)
            _ = try client.myName()
            return client
        }
        try services.secrets.write(words, as: "phrase")
        try services.secrets.write(device, as: "device-\(carrier.id)")
        listeners.removeValue(forKey: carrier.id)?.cancel()
        clients[carrier.id] = client
        problems[carrier.id] = nil
        listen(to: carrier)
        await refresh(carrier.id)
        Task { await syncAll(through: carrier.id) }
    }

    /// The name of a space on a server, if the server said it.
    func carriedName(of space: SpaceRef.ID, on carrier: SyncCarrierInfo) -> String? {
        carried[carrier.id]?.first { $0.id == space }?.name ?? library.spaces().first { $0.id == space }?.name
    }

    /// Brings a space the person chose on their other device, or goes on with one that had begun.
    /// One that is on this device already, from before it was disconnected, syncs again: what was
    /// written on both sides meanwhile is merged.
    func bringChosen(_ space: SpaceRef.ID, from carrier: SyncCarrierInfo) async throws {
        if let entry = book.spaces[space], entry.over == nil { await tryAgain(space) } else {
            func find() -> CarriedSpace? { carried[carrier.id]?.first { $0.id == space } }
            if find() == nil { await refresh(carrier.id) }
            guard let found = find() else { throw problems[carrier.id] ?? SyncProblem("devices_no_space") }
            try await bring(Offer(space: found, carrier: carrier))
        }
        switch status(of: space) {
        case .needsAttention(let problem): throw problem
        case .offline: throw SyncProblem("offline")
        default: break
        }
    }

    /// Whether there is a phrase the person has not kept yet.
    var phraseUnseen: Bool { book.phraseUnseen && isOn }
    /// The person says that they kept the phrase.
    func phraseKept() { book.phraseUnseen = false }

    /// Whether the phrase is still here though nothing syncs.
    var keepsPhrase: Bool { !isOn && phrase != nil }

    /// Forgets the recovery phrase on this device, because the person asked. Only once nothing
    /// syncs: nothing else ever does it.
    func forgetKeptPhrase() { if !isOn { forgetPhrase() } }

    private func forgetPhrase() {
        try? services.secrets.remove("phrase")
        myCode = nil
        book.phraseUnseen = false
    }

    private func keep(_ carrier: SyncCarrierInfo) {
        book.carriers.append(carrier)
        carriers = book.carriers
    }

    private func check(_ words: String) throws {
        do { _ = try services.folder(words, notes, mirrorFolder.appending(path: "folder").path(percentEncoded: false)) } catch let error as KnodeError {
            throw SyncProblem(StoreError(error))
        }
    }

    /// Where the core notes which copy of a space is this one. Always the same folder.
    private var notes: String {
        let notes = folder.appending(path: "notes", directoryHint: .isDirectory)
        try? FileManager.default.createDirectory(at: notes, withIntermediateDirectories: true)
        return notes.path(percentEncoded: false)
    }

    private func client(_ id: SyncCarrierInfo.ID) -> (any KnodeSyncProtocol)? {
        if let client = clients[id] { return client }
        guard let carrier = carriers.first(where: { $0.id == id }) else { return nil }
        guard let phrase else { problems[id] = SyncProblem("signed_out"); return nil }
        do {
            let client: any KnodeSyncProtocol
            switch carrier.kind {
            case .iCloud:
                let place = mirrorFolder.appending(path: "folder", directoryHint: .isDirectory)
                try FileManager.default.createDirectory(at: place, withIntermediateDirectories: true)
                client = try services.folder(phrase, notes, place.path(percentEncoded: false))
            case .server(let url):
                guard let device = try services.secrets.read("device-\(id)") else { problems[id] = SyncProblem("signed_out"); return nil }
                client = try services.server(phrase, notes, url, device, UIDevice.current.name)
            }
            clients[id] = client
            return client
        } catch {
            problems[id] = SyncProblem((error as? KnodeError).map(StoreError.init) ?? error)
            return nil
        }
    }

    /// The words as the core reads them, however they were typed or pasted.
    static func tidy(_ phrase: String) -> String {
        phrase.lowercased().split { !$0.isLetter }.joined(separator: " ")
    }

    /// An address as people type it, `notes.example.com`, as the core takes it.
    static func address(_ text: String) -> String {
        var text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        while text.hasSuffix("/") { text.removeLast() }
        return text.contains("://") || text.isEmpty ? text : "https://\(text)"
    }

    /// Stops using iCloud or a server on this device. Every space stays, and stops syncing. The
    /// phrase stays too, also after the last one: see `forgetKeptPhrase`. The answer is how many
    /// links made here go on working, which nothing on this device can end after. With
    /// `endingLinks` they end first, and nothing is removed if one does not.
    @discardableResult
    func remove(_ carrier: SyncCarrierInfo, endingLinks: Bool = false) async throws -> Int {
        await endLinks()
        if endingLinks {
            for (id, link) in book.linked ?? [:] where link.carrier == carrier.id {
                if case .ended = link.over { continue }
                try await stopSharing(id, on: carrier)
            }
        }
        let left = linksWorking(on: carrier)
        for (id, entry) in book.spaces where entry.carrier == carrier.id { try? await turnOff(id) }
        if carrier.isServer, let client = client(carrier.id) {
            try? await Self.call {
                if let device = try client.devices().first(where: \.current) { try client.signOut(device: device.id) }
            }
        }
        await drop(carrier)
        return left
    }

    private func drop(_ carrier: SyncCarrierInfo) async {
        listeners.removeValue(forKey: carrier.id)?.cancel()
        clients[carrier.id] = nil
        problems[carrier.id] = nil
        carried[carrier.id] = nil
        if carrier.kind == .iCloud {
            watching?.cancel()
            watching = nil
            await mirror?.stop()
            mirror = nil
            mirrorState = .off
            settled = nil
            try? FileManager.default.removeItem(at: mirrorFolder)
        }
        try? services.secrets.remove("device-\(carrier.id)")
        for (id, entry) in book.spaces where entry.carrier == carrier.id { forget(id) }
        book.carriers.removeAll { $0.id == carrier.id }
        carriers = book.carriers
        if carriers.isEmpty { myCode = nil }
    }

    // MARK: Spaces

    /// Starts syncing a space.
    func turnOn(_ space: SpaceRef.ID, through carrier: SyncCarrierInfo, as role: Role? = nil) async throws {
        if let there = book.spaces[space], there.carrier != carrier.id, there.over == nil { throw SyncProblem("other_carrier") }
        guard let client = client(carrier.id) else { throw problems[carrier.id] ?? SyncProblem("offline") }
        try await inLane(space) { try client.add(space: $0) }
        begin(space, carrier.id, as: role)
        await sync(space)
        await refresh(carrier.id)
    }

    /// `role` is what the server says until the first round, so that nobody writes where they
    /// only read.
    private func begin(_ space: SpaceRef.ID, _ carrier: SyncCarrierInfo.ID, as role: Role?) {
        reports[space] = nil
        failures[space] = nil
        book.spaces[space] = .init(carrier: carrier)
        book.spaces[space]?.role = role
        noteReadOnly()
    }

    /// Stops syncing a space here. Its notes stay, here and there.
    func turnOff(_ space: SpaceRef.ID) async throws {
        if let entry = book.spaces[space], entry.over == nil, let client = client(entry.carrier) {
            try await inLane(space) { try client.remove(space: $0) }
        }
        forget(space)
    }

    /// Nothing about the space is remembered any more, such as when it was deleted from the device.
    func forget(_ space: SpaceRef.ID) {
        book.spaces[space] = nil
        reports[space] = nil
        failures[space] = nil
        unsent.remove(space)
        lanes[space] = nil
        noteReadOnly()
        didChange?(space)
    }

    /// Makes a space here of one the person has elsewhere, with its first round.
    @discardableResult
    func bring(_ offer: Offer) async throws -> SpaceRef.ID {
        let id = offer.space.id
        if library.spaces().contains(where: { $0.id == id }) {
            try await turnOn(id, through: offer.carrier, as: Role(rawValue: offer.space.role))
            return id
        }
        guard let client = client(offer.carrier.id) else { throw problems[offer.carrier.id] ?? SyncProblem("offline") }
        let path = library.freeURL(for: offer.space.name).path(percentEncoded: false)
        do {
            try await library.gate.withFiles {
                do { _ = try client.bring(id: id, path: path) } catch let error as KnodeError { throw StoreError(error) }
            }
        } catch { throw SyncProblem(error) }
        begin(id, offer.carrier.id, as: Role(rawValue: offer.space.role))
        await sync(id)
        return id
    }

    /// Asks again for what was refused, which may have arrived broken.
    func tryAgain(_ space: SpaceRef.ID) async {
        failures[space] = nil
        if let carrier = carrier(of: space) {
            problems[carrier.id] = nil
            if let client = client(carrier.id), reports[space]?.refused.isEmpty == false {
                _ = try? await inLane(space) { try client.tryRefusedAgain(space: $0) }
            }
            listen(to: carrier)
            if carrier.kind == .iCloud { await mirror?.syncNow() }
        }
        await sync(space)
    }

    /// Brings a file of a note that is not on this device. False when its carrier has not got it yet.
    func fetchFile(_ hash: String, of space: SpaceRef.ID) async throws -> Bool {
        guard let carrier = carrier(of: space), let client = client(carrier.id) else { return false }
        for turn in 0..<3 {
            if try await inLane(space, { try client.fetchFile(space: $0, hash: hash) }) { return true }
            // A big file leaves the folder of iCloud: asking left a mark, and the mirror brings it.
            guard carrier.kind == .iCloud, turn < 2 else { return false }
            await mirror?.syncNow()
        }
        return false
    }

    // MARK: People

    /// Does something with the people of a space, and then reads what it changed.
    private func team<T: Sendable>(_ space: SpaceRef.ID, then syncs: Bool = true, _ work: @escaping @Sendable (any KnodeSyncProtocol, KnodeSpace) throws -> T) async throws -> T {
        guard let carrier = carrier(of: space), carrier.isServer else { throw SyncProblem("no_teams") }
        guard let client = client(carrier.id) else { throw problems[carrier.id] ?? SyncProblem("offline") }
        let done = try await inLane(space) { try work(client, $0) }
        if syncs { Task { await sync(space) } }
        return done
    }

    func people(in space: SpaceRef.ID) async throws -> [TeamPerson] { try await team(space, then: false) { try $0.people(space: $1) } }

    func invites(to space: SpaceRef.ID) async throws -> [TeamInvite] { try await team(space, then: false) { try $0.invites(space: $1) } }

    func invite(to space: SpaceRef.ID, as role: Role, days: Int) async throws -> NewTeamInvite {
        try await team(space) { try $0.invite(space: $1, role: role.rawValue, expiresIn: Int64(days) * 86_400) }
    }

    func cancelInvite(_ id: String, to space: SpaceRef.ID) async throws { try await team(space) { try $0.cancelInvite(space: $1, id: id) } }

    func letIn(_ account: String, to space: SpaceRef.ID, as role: Role) async throws {
        try await team(space) { try $0.letIn(space: $1, account: account, role: role.rawValue) }
    }

    func refuse(_ account: String, in space: SpaceRef.ID) async throws { try await team(space) { try $0.refuse(space: $1, account: account) } }

    func setRole(_ role: Role, of account: String, in space: SpaceRef.ID) async throws {
        try await team(space) { try $0.setRole(space: $1, account: account, role: role.rawValue) }
    }

    func removePerson(_ account: String, from space: SpaceRef.ID) async throws { try await team(space) { try $0.removePerson(space: $1, account: account) } }

    func passOwnership(of space: SpaceRef.ID, to account: String) async throws { try await team(space) { try $0.passOwnership(space: $1, account: account) } }

    func changeKey(of space: SpaceRef.ID) async throws { try await team(space) { try $0.changeKey(space: $1) } }

    func leaveSpace(_ space: SpaceRef.ID) async throws {
        let carrier = carrier(of: space)
        try await team(space, then: false) { try $0.leave(space: $1) }
        forget(space)
        if let carrier { await refresh(carrier.id) }
    }

    /// Deletes a space from its server, for everyone. The copies stay on the devices. The files this
    /// device lacks come first; unless `anyway`, it is refused while one cannot come.
    func deleteFromServer(_ space: SpaceRef.ID, typed name: String, anyway: Bool = false) async throws {
        let carrier = carrier(of: space)
        try await team(space, then: false) {
            if anyway { try $0.deleteSpaceAnyway(space: $1, name: name) } else { try $0.deleteSpace(space: $1, name: name) }
        }
        forget(space)
        if let carrier { await refresh(carrier.id) }
    }

    /// Who made some changes, by their id. Empty for a space only this person writes in.
    func authors(of changes: [Int64], in space: SpaceRef.ID) async -> [Int64: ChangeAuthor] {
        guard isShared(space), !changes.isEmpty else { return [:] }
        let found = (try? await team(space, then: false) { try $0.authors(space: $1, changes: changes) }) ?? []
        return Dictionary(found.map { ($0.change, $0) }) { first, _ in first }
    }

    // MARK: An invitation

    /// What a link says before this person accepts anything.
    enum Invitation: Hashable {
        /// This device does not use that server yet: an account there comes first.
        case newServer(name: String, address: String)
        case known(TeamInvited)
    }

    /// Reads a link. Never written down anywhere: whoever has it can come in.
    func look(at link: String) async throws -> Invitation {
        let link = link.trimmingCharacters(in: .whitespacesAndNewlines)
        let found = try read(link)
        guard let carrier = server(at: found.server), let client = client(carrier.id) else {
            return .newServer(name: SyncCarrierInfo(id: "", kind: .server(found.server)).name, address: found.server)
        }
        return .known(try await Self.call { try client.lookAtInvite(link: link) })
    }

    /// Accepts a link, opening an account on its server first when there is none. Returns whether
    /// the recovery phrase was made now, to show it.
    func accept(_ link: String, name: String) async throws -> Bool {
        let link = link.trimmingCharacters(in: .whitespacesAndNewlines)
        let found = try read(link)
        var isNew = false
        if server(at: found.server) == nil { isNew = try await setUpServer(found.server, name: name, code: found.code) }
        guard let carrier = server(at: found.server), let client = client(carrier.id) else { throw SyncProblem("offline") }
        do { _ = try await Self.call { try client.acceptInvite(link: link) } } catch {
            // The account is there and its phrase was never shown: that comes first.
            guard isNew else { throw error }
            acceptProblem = SyncProblem(error)
        }
        await refresh(carrier.id)
        return isNew
    }

    /// Why an invitation was not accepted after the account for it was opened.
    private(set) var acceptProblem: SyncProblem?
    func forgetAcceptProblem() { acceptProblem = nil }

    private func read(_ link: String) throws -> TeamInviteLink {
        do { return try services.readLink(link) } catch let error as KnodeError { throw SyncProblem(StoreError(error)) }
    }

    private func server(at url: String) -> SyncCarrierInfo? { servers.first { $0.address.map(Self.address) == Self.address(url) } }

    // MARK: The account on a server

    private func ask<T: Sendable>(_ carrier: SyncCarrierInfo, _ work: @escaping @Sendable (any KnodeSyncProtocol) throws -> T) async throws -> T {
        guard let client = client(carrier.id) else { throw problems[carrier.id] ?? SyncProblem("offline") }
        return try await Self.call { try work(client) }
    }

    func devices(on carrier: SyncCarrierInfo) async throws -> [SyncDevice] { try await ask(carrier) { try $0.devices() } }
    func renameDevice(_ device: String, to name: String, on carrier: SyncCarrierInfo) async throws { try await ask(carrier) { try $0.renameDevice(device: device, name: name) } }
    func signOut(_ device: String, on carrier: SyncCarrierInfo) async throws { try await ask(carrier) { try $0.signOut(device: device) } }
    func myName(on carrier: SyncCarrierInfo) async throws -> String { try await ask(carrier) { try $0.myName() } }
    func rename(_ name: String, on carrier: SyncCarrierInfo) async throws { try await ask(carrier) { try $0.renameMe(name: name) } }

    /// Deletes the account on a server, with the spaces only this person is in. All copies stay.
    /// What this device lacks comes first; unless `anyway`, it is refused while something cannot.
    func deleteAccount(on carrier: SyncCarrierInfo, anyway: Bool = false) async throws {
        var here: [KnodeSpace] = []
        for (id, entry) in book.spaces where entry.carrier == carrier.id && entry.over == nil {
            // One that does not open is not here: the core refuses and says so.
            if let space = try? await inLane(id, { $0 }) { here.append(space) }
        }
        let spaces = here
        try await ask(carrier) { try $0.deleteAccountWith(spaces: spaces, anyway: anyway) }
        // The server deletes the links of the account with it.
        for (id, link) in book.linked ?? [:] where link.carrier == carrier.id { forgetLink(id) }
        for (id, entry) in book.spaces where entry.carrier == carrier.id { try? await turnOff(id) }
        await drop(carrier)
    }

    // MARK: Read-only links

    func share(_ note: Node.ID, title: String, of space: SpaceRef.ID, days: Int?) async throws -> NewNoteLink {
        let made = try await team(space, then: false) { try $0.shareNote(space: $1, note: note, expiresIn: days.map { Int64($0) * 86_400 }) }
        await keep(made, title: title, of: space, days: days)
        return made
    }

    func projects(of space: SpaceRef.ID) async -> [Project] { (try? await inLane(space) { try $0.projects() }) ?? [] }

    /// What a link to a whole space, or to one of its projects, would show now.
    func previewLink(to space: SpaceRef.ID, project: String? = nil, everything: Bool) async throws -> SpaceLinkContents {
        try await team(space, then: false) { try $0.previewSpaceLink(space: $1, project: project, everything: everything) }
    }

    /// Makes a link that shows what the person saw in `contents`, and nothing else: it is refused if that changed.
    func share(_ space: SpaceRef.ID, project: String? = nil, everything: Bool, contents: SpaceLinkContents, days: Int?) async throws -> NewNoteLink {
        let made = try await team(space, then: false) {
            try $0.shareSpace(space: $1, project: project, everything: everything, digest: contents.digest, expiresIn: days.map { Int64($0) * 86_400 })
        }
        await keep(made, title: project == nil ? String(localized: "All the notes of \(contents.name)") : String(localized: "The project \(contents.name)"), of: space, days: days)
        return made
    }

    private func keep(_ made: NewNoteLink, title: String, of space: SpaceRef.ID, days: Int?) async {
        book.links[made.id] = title
        guard let carrier = carrier(of: space) else { return }
        let ends = days.map { Date.now.addingTimeInterval(Double($0) * 86_400) }
        book.linked = (book.linked ?? [:]).merging([made.id: .init(space: space, carrier: carrier.id, notes: made.shown, ends: ends)]) { $1 }
        // Something may have been erased while the server answered.
        await endLinksOfErased(in: space)
    }

    /// The links this device made that show a note, asking no server.
    func links(showing note: Node.ID) -> [OpenLink] {
        (book.linked ?? [:]).filter { $0.value.over == nil && $0.value.works && $0.value.notes.contains(note) }
            .map { OpenLink(id: $0.key, title: book.links[$0.key]) }.sorted { $0.id < $1.id }
    }

    /// How many links this device made work on a server, as far as it knows, with those that wait to end.
    func linksWorking(on carrier: SyncCarrierInfo) -> Int {
        (book.linked ?? [:]).values.filter { $0.carrier == carrier.id && ($0.over == .ending || $0.over == nil && $0.works) }.count
    }

    /// Ends several links. One that fails does not keep the others, and is said at the end.
    func stopSharing(_ links: [OpenLink]) async throws {
        var problem: (any Error)?
        for link in links {
            // One that this device knows no more ended already.
            guard let id = book.linked?[link.id]?.carrier else { continue }
            guard let carrier = book.carriers.first(where: { $0.id == id }) else {
                problem = problem ?? SyncProblem("link_server_gone")
                continue
            }
            do { try await stopSharing(link.id, on: carrier) } catch { problem = problem ?? error }
        }
        if let problem { throw problem }
    }

    /// Ends the links that show a note that was erased for good in the space, here or on another
    /// device, also if they were made before the note moved there. One whose server does not
    /// answer waits for the next round.
    func endLinksOfErased(in space: SpaceRef.ID) async {
        guard book.linked?.isEmpty == false else { return }
        let links = (book.linked ?? [:]).filter { $0.value.over == nil }.mapValues(\.notes)
        let erased = try? await inLane(space) { space in try links.mapValues { try space.gone(ids: $0).erased } }
        for (id, notes) in erased ?? [:] where !notes.isEmpty {
            guard await !nowhere(notes, but: space).isEmpty else { continue }
            book.linked?[id]?.over = .ending
        }
        await endLinks()
    }

    /// Which of these notes no other space of this device has: a project that moves keeps its notes.
    private func nowhere(_ notes: [Node.ID], but space: SpaceRef.ID) async -> [Node.ID] {
        var left = notes
        for other in library.spaces() where other.id != space && !left.isEmpty {
            let asked = left
            guard let gone = try? await inLane(other.id, { try $0.gone(ids: asked) }) else { continue }
            let missing = Set(gone.deleted + gone.erased)
            left.removeAll { !missing.contains($0) }
        }
        return left
    }

    private func endLinks() async {
        for (id, link) in book.linked ?? [:] where link.over == .ending {
            guard let carrier = book.carriers.first(where: { $0.id == link.carrier }), await ends(id, on: carrier) else { continue }
            book.linked?[id]?.over = .ended(.now)
        }
    }

    /// Whether the server says that a link is not there any more.
    private func ends(_ id: String, on carrier: SyncCarrierInfo) async -> Bool {
        do { try await end(id, on: carrier) } catch { return false }
        return true
    }

    private func end(_ id: String, on carrier: SyncCarrierInfo) async throws {
        do { try await ask(carrier) { try $0.stopSharing(id: id) } } catch {
            // Only the server says this, and never something in front of it.
            guard SyncProblem(error).code == "not_found" else { throw error }
        }
    }

    /// How much a space takes on its server; `nil` when it does not say.
    func cloudStorage(of space: SpaceRef.ID) async -> CloudStorage? {
        try? await team(space, then: false) { try $0.cloudStorage(space: $1) }
    }

    /// The links that work, and those that ended because of a note that was erased, for 30 days.
    func sharedNotes(on carrier: SyncCarrierInfo) async throws -> [OpenLink] {
        let before = (book.linked ?? [:]).filter { $0.value.carrier == carrier.id }
        for space in Set(before.values.map(\.space)) { await endLinksOfErased(in: space) }
        var found = try await ask(carrier) { try $0.sharedNotes() }
        // One taken for ended that the server still has works: it is ended for real.
        let wrong = found.map(\.id).filter { if case .ended = book.linked?[$0]?.over { true } else { false } }
        if !wrong.isEmpty {
            for id in wrong { book.linked?[id]?.over = .ending }
            await endLinks()
            found = try await ask(carrier) { try $0.sharedNotes() }
        }
        let there = Set(found.map(\.id))
        // Those that ended by themselves or from another device, and those told long enough.
        for id in before.keys {
            let done = switch book.linked?[id]?.over {
            case nil, .ending: !there.contains(id)
            case .ended(let at): at < .now.addingTimeInterval(-30 * 86_400)
            }
            if done { forgetLink(id) }
        }
        var links: [OpenLink] = []
        for link in found {
            let kept = book.linked?[link.id]
            let gone = if let kept, kept.over == nil { await isGone(kept) } else { false }
            links.append(OpenLink(id: link.id, title: book.links[link.id], expiresAt: link.expiresAt, isGone: gone, over: kept?.over))
        }
        for (id, link) in book.linked ?? [:] where link.carrier == carrier.id && !there.contains(id) {
            if case .ended = link.over { links.append(OpenLink(id: id, title: book.links[id], over: link.over)) }
        }
        return links
    }

    /// Whether something a link shows is in no space of this device any more.
    private func isGone(_ link: SyncBook.Linked) async -> Bool {
        var missing = link.notes
        if library.spaces().contains(where: { $0.id == link.space }) {
            guard let gone = try? await inLane(link.space, { try $0.gone(ids: link.notes) }) else { return false }
            missing = gone.deleted + gone.erased
        }
        return await !nowhere(missing, but: link.space).isEmpty
    }

    /// The links made here on a server, as this device knows them, for when it does not answer.
    func knownLinks(on carrier: SyncCarrierInfo) -> [OpenLink] {
        (book.linked ?? [:]).filter { $0.value.carrier == carrier.id && ($0.value.over != nil || $0.value.works) }
            .map { OpenLink(id: $0.key, title: book.links[$0.key], expiresAt: $0.value.ends.map { Int64($0.timeIntervalSince1970) }, over: $0.value.over) }
            .sorted { $0.id < $1.id }
    }

    /// Stops a link, or takes one that ended already off the list. It leaves the list only when
    /// the server says that it does not have it.
    func stopSharing(_ id: String, on carrier: SyncCarrierInfo) async throws {
        try await end(id, on: carrier)
        forgetLink(id)
    }

    private func forgetLink(_ id: String) {
        book.links[id] = nil
        book.linked?[id] = nil
    }

    /// Whether to say that a space can only be read, which is said once.
    func saysReadOnly(_ space: SpaceRef.ID) -> Bool { !canWrite(in: space) && book.spaces[space]?.toldReadOnly == false }
    func readOnlySaid(_ space: SpaceRef.ID) { book.spaces[space]?.toldReadOnly = true }
}
