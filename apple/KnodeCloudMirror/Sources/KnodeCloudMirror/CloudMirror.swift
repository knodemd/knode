import Foundation

/// Keeps the folder the core syncs through the same as a store, such as iCloud, so the devices of
/// one person share it. Everything in the folder is sealed by the core before it gets here.
///
/// - The core writes and reads the folder whenever it wants, as `FolderTransport` or
///   `KnodeSync.throughFolder`. Tell the mirror with `folderChanged()` after a round of sync; on
///   the Mac it also notices by itself.
/// - A file here that the store lacks goes up, and one it has comes down. A file that is missing
///   here was deleted only when a snapshot of the core covers it; any other comes back.
/// - The entries of the log of a space are made once. When two devices made the same one, that of
///   the store stays, the space in the folder goes back to what the store has, and the core of
///   this device sends again what it had, under the key that stayed.
/// - Big files leave the folder once the store has them. The core asks for one with a mark: call
///   `folderChanged()` when `KnodeSync.fetchFile` says it is not here yet, and ask again later.
///
/// On iOS: `start()` at launch and on return, `syncNow()` in a background task, and `stop()` when
/// the app leaves. Nothing here opens a space, so it needs no `SpaceGate`.
public actor CloudMirror: RemoteStoreDelegate {
    private let folder: URL
    private let keeping: URL
    private let store: any RemoteStore
    private let retryAfter: TimeInterval

    private var journal = Journal()
    private var running = false
    /// The account the store said last, since it started.
    private var told: String?
    private var condition = RemoteCondition.working
    private var saves: Set<String> = []
    private var deletes: Set<String> = []
    private var staged: [String: Staged] = [:]
    private var bringing = 0
    private var fetching: Task<Void, Never>?
    private var again: Task<Void, Never>?
    private var retry: Task<Void, Never>?
    private var halves: [String: Double] = [:]
    /// Files to try again later, not in the next pass.
    private var late: Set<String> = []
    private var isFull = false
    private var refused: [String: String] = [:]
    private var problem: String?
    private var settled: Date?
    private var watchers: [UUID: AsyncStream<MirrorState>.Continuation] = [:]
    #if os(macOS)
    private var watch: FolderWatch?
    #endif

    private struct Staged {
        let copy: URL
        let hash: Data
        let size: Int
        let modified: Double
    }

    private struct Local {
        let path: MirrorPath
        let size: Int
        let modified: Double

        init?(_ path: MirrorPath, _ found: [FileAttributeKey: Any]) {
            guard found[.type] as? FileAttributeType == .typeRegular, let size = found[.size] as? Int else { return nil }
            self.path = path
            self.size = size
            modified = (found[.modificationDate] as? Date)?.timeIntervalSinceReferenceDate ?? 0
        }
    }

    private struct Plan {
        var saves: [String] = []
        var deletes: [String] = []
        var fetches: [String] = []
    }

    /// The folder is another one, or was emptied.
    private struct Strange: Error {}

    public private(set) var state = MirrorState.off

    /// `state` is a folder only this mirror uses, outside `folder`: what it knows of the store.
    public init(folder: URL, state: URL, store: any RemoteStore, retryAfter: TimeInterval = 600) {
        self.folder = folder
        keeping = state
        self.store = store
        self.retryAfter = retryAfter
    }

    // MARK: What a screen calls

    /// Starts, or goes on where it was. The folder is made when it is not there.
    public func start() async throws {
        guard !running else { return }
        let files = FileManager.default
        try files.createDirectory(at: folder, withIntermediateDirectories: true)
        try files.createDirectory(at: keeping, withIntermediateDirectories: true)
        try? files.removeItem(at: outbox)
        try files.createDirectory(at: outbox, withIntermediateDirectories: true)
        told = nil
        let known = Journal.read(journalFile)
        let marked = readMark()
        journal = known ?? Journal()
        let fresh = known == nil || !isOurs
        if fresh { try adoptFolder(as: marked?.account ?? journal.account) }
        if known == nil, let marked, marked.account == nil {
            // It went to some account, and nothing here says which.
            journal.attention = .otherAccount
            keep()
        }
        forgetPending()
        running = true
        #if os(macOS)
        watch = FolderWatch(folder) { [weak self] in Task { await self?.folderChanged() } }
        #endif
        do {
            try await store.start(self, fresh: fresh)
        } catch {
            await stop()
            throw error
        }
        await pass()
    }

    /// Stops. What waits stays noted, and nothing is taken as deleted meanwhile.
    public func stop() async {
        guard running else { return }
        running = false
        told = nil
        #if os(macOS)
        watch = nil
        #endif
        for task in [fetching, again, retry] { task?.cancel() }
        (fetching, again, retry) = (nil, nil, nil)
        await store.stop()
        show()
    }

    /// The core wrote in the folder, or asked for a big file.
    public func folderChanged() async { await pass() }

    /// Brings and sends everything now, and returns when it is done or cannot go on.
    public func syncNow() async {
        guard running else { return }
        isFull = false
        refused = [:]
        await pass()
        for _ in 0..<20 {
            await again?.value
            await store.syncNow()
            await fetching?.value
            await pass()
            await fetching?.value
            let waits = !saves.isEmpty || !deletes.isEmpty || again != nil
            if !waits || condition != .working || isFull || journal.attention != nil || !running { break }
        }
        show()
    }

    /// After `needsAttention(.otherAccount)` or `(.erased)`: copies the folder to the account of
    /// now, and brings what it has. While nobody can say which account that is, such as with no
    /// connection, it stays as it was: after `.erased` it goes on by itself once the same account
    /// is there, and after `.otherAccount` the person has to say so again.
    public func startAgain() async throws {
        if !running { try await start() }
        guard let told else {
            journal.accepted = journal.attention == .erased
            keep()
            return
        }
        // It answers what is asked now. After another account, the erased one is asked too.
        if journal.attention == .erased { journal.erased = nil }
        try adoptFolder(as: told)
        forgetPending()
        try await store.start(self, fresh: true)
        await pass()
    }

    /// The state now and each one after.
    public func states() -> AsyncStream<MirrorState> {
        let (stream, continuation) = AsyncStream.makeStream(of: MirrorState.self, bufferingPolicy: .bufferingNewest(1))
        let id = UUID()
        watchers[id] = continuation
        continuation.onTermination = { [weak self] _ in Task { await self?.forget(id) } }
        continuation.yield(state)
        return stream
    }

    private func forget(_ watcher: UUID) { watchers[watcher] = nil }

    // MARK: What the store calls

    public func outgoing(_ path: String) async -> OutgoingFile? {
        unstage(path)
        guard running, isKnown, let file = MirrorPath(path),
            file.logNumber == 1 || journal.files[MirrorPath.log(file.space, 1)] != nil,
            journal.files[path] == nil || file.kind == .snapshot,
            let local = local(file)
        else {
            saves.remove(path)
            return nil
        }
        // A copy, which costs no room on APFS: the core may write the file again meanwhile.
        let copy = outbox.appending(path: UUID().uuidString)
        do {
            try FileManager.default.copyItem(at: url(path), to: copy)
            let hash = try sha256(of: copy)
            guard file.isWhole(hash), hash != journal.files[path]?.hash else {
                // Half written, or written again as it was: not looked at until it changes.
                if file.isWhole(hash) {
                    journal.files[path]?.size = local.size
                    journal.files[path]?.modified = local.modified
                } else {
                    halves[path] = local.modified
                }
                try? FileManager.default.removeItem(at: copy)
                saves.remove(path)
                return nil
            }
            staged[path] = Staged(copy: copy, hash: hash, size: local.size, modified: local.modified)
            return OutgoingFile(content: copy, tag: journal.files[path]?.tag)
        } catch {
            try? FileManager.default.removeItem(at: copy)
            saves.remove(path)
            return nil
        }
    }

    public func handle(_ event: RemoteEvent) async {
        guard running else { return }
        switch event {
        case .account(let account):
            if condition == .noAccount { condition = .working }
            told = account
            // The first one ever. Without a journal there is one in the mark, or a question.
            if journal.account == nil, journal.attention == nil { journal.account = account }
            if journal.account != account {
                journal.attention = .otherAccount
                forgetPending()
            } else {
                // A store forgets what was waiting when the account changes.
                forgetPending()
                noteAccount()
                if journal.accepted == true {
                    (journal.erased, journal.accepted) = (nil, nil)
                    journal.attention = nil
                    beginAgain()
                } else if journal.attention == .otherAccount {
                    journal.attention = journal.erased == true ? .erased : nil
                    if journal.attention == nil { beginAgain() }
                }
            }
        case .condition(let now):
            guard now != condition else { return }
            condition = now
            if now == .noAccount { told = nil }
            if now == .working { late = [] }
        case .erased:
            journal.erased = true
            if journal.attention != .otherAccount { journal.attention = .erased }
            journal.accepted = nil
            forgetPending()
        case .arrived, .removed, .caughtUp, .saved, .deleted, .taken, .failed:
            guard journal.attention == nil else { return }
            note(event)
        }
        keep()
        await pass()
    }

    private func note(_ event: RemoteEvent) {
        switch event {
        case .arrived(let files):
            // The log first: what else came with it is read against it.
            let known = files.compactMap { file in MirrorPath(file.path).map { ($0, file) } }
            for (path, file) in known.sorted(by: { ($0.0.logNumber ?? .max) < ($1.0.logNumber ?? .max) }) {
                take(path, file)
            }
        case .removed(let paths):
            journal.removed.formUnion(paths.filter { journal.files[$0] != nil })
        case .caughtUp:
            settleRemoved()
            forgetLostMarks()
            settled = Date()
        case .saved(let files):
            for file in files { sent(file.path, tag: file.tag) }
        case .deleted(let paths):
            for path in paths {
                deletes.remove(path)
                if let file = MirrorPath(path), local(file) == nil { journal.files[path] = nil }
            }
        case .taken(let file):
            saves.remove(file.path)
            unstage(file.path)
            if let path = MirrorPath(file.path) { take(path, file) }
        case .failed(let path, let failure):
            saves.remove(path)
            deletes.remove(path)
            unstage(path)
            switch failure {
            case .quota:
                isFull = true
                retry(in: retryAfter)
            case .later(let seconds):
                refused[path] = nil
                late.insert(path)
                retry(in: seconds ?? retryAfter)
            case .gone:
                journal.files[path] = nil
            case .refused(let why):
                refused[path] = why
            }
        case .account, .condition, .erased:
            break
        }
    }

    // MARK: From here to the store

    private func pass() async {
        guard running else { return }
        guard journal.attention == nil else { return show() }
        do {
            let plan = try look()
            problem = nil
            keep()
            // Nothing goes up, or is asked for, before the account is known to be the one.
            guard isKnown else { return show() }
            saves.formUnion(plan.saves)
            deletes.formUnion(plan.deletes)
            fetch(plan.fetches)
            show()
            if !plan.saves.isEmpty || !plan.deletes.isEmpty {
                await store.send(saves: plan.saves, deletes: plan.deletes)
            }
        } catch is Strange {
            beginAgain()
        } catch {
            problem = error.localizedDescription
            retry(in: retryAfter)
            show()
        }
    }

    /// Compares the folder with what the store has.
    private func look() throws -> Plan {
        guard isOurs else { throw Strange() }
        let here = try walk()
        // Emptied while it was read: what is missing in it tells nothing.
        guard isOurs else { throw Strange() }
        var plan = Plan()
        let spaces = Dictionary(grouping: here.values, by: \.path.space)
        for (space, files) in spaces { plan.saves += toSend(space, files) }
        var covers: [String: [(cursor: Cursor, sent: Bool)]] = [:]
        for (path, entry) in journal.files {
            guard let file = MirrorPath(path) else { continue }
            let local = here[path]
            if file.isBlob {
                tidy(file, entry, local, &plan)
            } else if !entry.here {
                plan.fetches.append(path)
            } else if local == nil, wasCut(file, entry) {
                // Only what the core says it took out. An entry that is missing for any other
                // reason comes back.
                if !deletes.contains(path), !journal.removed.contains(path) { plan.deletes.append(path) }
            } else if local == nil, !deletes.contains(path), !journal.removed.contains(path) {
                let known = covers[file.space] ?? cursors(spaces[file.space] ?? [])
                covers[file.space] = known
                let by = known.filter { isCovered(file, entry, by: $0.cursor, here: spaces[file.space] ?? []) }
                if by.contains(where: \.sent) {
                    plan.deletes.append(path)
                } else if by.isEmpty {
                    journal.files[path]?.here = false
                    plan.fetches.append(path)
                }
            }
        }
        plan.fetches.removeAll { late.contains($0) }
        return plan
    }

    /// Where the core keeps an entry it took out of the log, as one of a branch that lost: by its
    /// number and its hash.
    private func aside(_ file: MirrorPath, _ hash: Data) -> URL? {
        guard let number = file.logNumber, number > 1 else { return nil }
        let mark = hash.prefix(8).map { String(format: "%02x", $0) }.joined()
        let digits = String(number)
        let name = String(repeating: "0", count: max(0, 20 - digits.count)) + digits
        return url("spaces/\(file.space)/cut/\(name)-\(mark)")
    }

    /// Whether the core took this entry out of the log.
    private func wasCut(_ file: MirrorPath, _ entry: Journal.Entry) -> Bool {
        guard let hash = entry.hash, let aside = aside(file, hash) else { return false }
        return (try? sha256(of: aside)) == hash
    }

    /// The files of a space to send. Its log goes in order, each entry once the one before is
    /// there, and nothing else goes before it: what is made under an entry the store does not take
    /// is of no use to anyone.
    private func toSend(_ space: String, _ files: [Local]) -> [String] {
        let isNew = { [self] (local: Local) in
            let path = local.path.text
            guard !saves.contains(path), refused[path] == nil, !late.contains(path), !isFull else { return false }
            guard let entry = journal.files[path] else { return halves[path] != local.modified }
            return local.path.kind == .snapshot && entry.here
                && (entry.size != local.size || entry.modified != local.modified)
        }
        let log = files.filter { $0.path.logNumber != nil }.sorted { $0.path.logNumber! < $1.path.logNumber! }
        let unsent = log.first { journal.files[$0.path.text] == nil }
        guard let first = journal.files[MirrorPath.log(space, 1)], first.here else {
            return unsent.map { $0.path.logNumber == 1 && isNew($0) ? [$0.path.text] : [] } ?? []
        }
        guard let unsent else { return files.filter(isNew).map(\.path.text) }
        let keys = files.filter { $0.path.kind == .key && journal.files[$0.path.text] == nil }
        if !keys.isEmpty { return keys.filter(isNew).map(\.path.text) }
        let before = (1..<unsent.path.logNumber!).allSatisfy {
            journal.files[MirrorPath.log(space, $0)]?.here == true
        }
        return before && isNew(unsent) ? [unsent.path.text] : []
    }

    private func sent(_ path: String, tag: Data?) {
        saves.remove(path)
        guard let file = MirrorPath(path) else { return }
        let copy = staged[path]
        defer { unstage(path) }
        // Sent before the app was closed, when nobody could note it.
        guard let hash = copy?.hash ?? (try? sha256(of: url(path))) else { return }
        journal.files[path] = Journal.Entry(
            hash: hash, size: copy?.size, modified: copy?.modified, here: true,
            tag: file.kind == .snapshot ? tag : nil,
            cursor: file.kind == .snapshot ? copy.flatMap { Cursor.text(of: $0.copy) } : nil
        )
    }

    /// Takes a big file out of the folder once the store has it and nobody waits for it.
    private func tidy(_ file: MirrorPath, _ entry: Journal.Entry, _ local: Local?, _ plan: inout Plan) {
        let place = url(file.text)
        let away = place.appendingPathExtension("away")
        let wanted = exists(place.appendingPathExtension("want"))
        if local != nil {
            guard !wanted else { return }
            do {
                try write(Data(), to: away)
                try FileManager.default.removeItem(at: place)
                journal.files[file.text]?.here = false
            } catch {
                return
            }
        } else {
            journal.files[file.text]?.here = false
            if wanted { plan.fetches.append(file.text) }
            if !exists(away) { try? write(Data(), to: away) }
        }
    }

    // MARK: From the store to here

    private func take(_ path: MirrorPath, _ file: RemoteFile) {
        journal.removed.remove(path.text)
        let before = journal.files[path.text]
        guard let content = file.content else {
            if before == nil { journal.files[path.text] = Journal.Entry(here: false) }
            return
        }
        defer { try? FileManager.default.removeItem(at: content) }
        do {
            let hash = try sha256(of: content)
            guard path.isWhole(hash) else {
                if before?.hash == nil {
                    journal.files[path.text] = Journal.Entry(here: false)
                    late.insert(path.text)
                    retry(in: retryAfter)
                }
                return
            }
            let tag = path.kind == .snapshot ? file.tag : nil
            let cursor = path.kind == .snapshot ? Cursor.text(of: content) : nil
            var entry = Journal.Entry(hash: hash, here: true, tag: tag, cursor: cursor)
            if let local = local(path) {
                let ours = try sha256(of: url(path.text))
                if ours == hash {
                    (entry.size, entry.modified) = (local.size, local.modified)
                    journal.files[path.text] = entry
                    return
                }
                if path.kind == .snapshot, ours != before?.hash {
                    // Written here since. It is of this device, and goes up next.
                    journal.files[path.text] = entry
                    return
                }
                if path.logNumber != nil { try giveWay(path.space) }
            }
            // If it cannot be written it is asked for again.
            journal.files[path.text] = Journal.Entry(here: false, tag: tag)
            try place(content, at: url(path.text))
            if let local = local(path) { (entry.size, entry.modified) = (local.size, local.modified) }
            journal.files[path.text] = entry
        } catch {
            if journal.files[path.text] == nil { journal.files[path.text] = Journal.Entry(here: false) }
            late.insert(path.text)
            problem = error.localizedDescription
            retry(in: retryAfter)
        }
    }

    /// Another device made an entry of the log first. The space goes back to what the store has,
    /// all at once, so the core never sees half of each.
    private func giveWay(_ space: String) throws {
        let files = FileManager.default
        let aside = folder.appending(path: ".\(UUID().uuidString)")
        defer { try? files.removeItem(at: aside) }
        let root = "spaces/\(space)/"
        for (path, entry) in journal.files where path.hasPrefix(root) {
            guard let file = MirrorPath(path) else { continue }
            let to = aside.appending(path: path.dropFirst(root.count))
            let now = local(file)
            if entry.here, let now, now.size == entry.size, now.modified == entry.modified {
                try files.createDirectory(at: to.deletingLastPathComponent(), withIntermediateDirectories: true)
                try files.linkItem(at: url(path), to: to)
            } else {
                journal.files[path]?.here = false
                if file.isBlob { try write(Data(), to: to.appendingPathExtension("away")) }
            }
        }
        try files.createDirectory(at: aside, withIntermediateDirectories: true)
        let place = folder.appending(path: "spaces/\(space)")
        if renamex_np(aside.path, place.path, UInt32(RENAME_SWAP)) != 0 {
            // A disk that cannot swap two folders.
            try files.removeItem(at: place)
            try files.moveItem(at: aside, to: place)
        }
        saves = saves.filter { !$0.hasPrefix(root) }
        deletes = deletes.filter { !$0.hasPrefix(root) }
    }

    /// What the store no longer has goes from here only when a snapshot that is here covers it, as
    /// the core itself would do. An entry of a log leaves the store only when a core took it out, so
    /// it is put aside here too: the core of this device gives it back if it is of its log. Anything
    /// else goes up again.
    private func settleRemoved() {
        guard !journal.removed.isEmpty, let here = try? walk() else { return }
        let spaces = Dictionary(grouping: here.values, by: \.path.space)
        for path in journal.removed {
            defer { journal.files[path] = nil }
            guard let file = MirrorPath(path), let entry = journal.files[path] else { continue }
            if file.isBlob { try? FileManager.default.removeItem(at: url(path).appendingPathExtension("away")) }
            let around = spaces[file.space] ?? []
            guard here[path] != nil else { continue }
            if let hash = entry.hash, let aside = aside(file, hash) {
                let files = FileManager.default
                try? files.createDirectory(at: aside.deletingLastPathComponent(), withIntermediateDirectories: true)
                try? files.removeItem(at: aside)
                try? files.moveItem(at: url(path), to: aside)
                continue
            }
            var held = entry
            if file.kind == .snapshot { held.cursor = Cursor.text(of: url(path)) }
            let covered = cursors(around.filter { $0.path != file })
                .contains { isCovered(file, held, by: $0.cursor, here: around) }
            if covered { try? FileManager.default.removeItem(at: url(path)) }
        }
        journal.removed = []
    }

    /// Marks of files the store does not have, such as after everything in it was deleted.
    private func forgetLostMarks() {
        let root = folder.appending(path: "spaces")
        guard let all = FileManager.default.enumerator(atPath: root.path) else { return }
        for case let name as String in all where name.hasSuffix(".away") {
            let path = "spaces/" + name.dropLast(5)
            if MirrorPath(path)?.isBlob == true, journal.files[path] == nil {
                try? FileManager.default.removeItem(at: root.appending(path: name))
            }
        }
    }

    private func fetch(_ paths: [String]) {
        guard fetching == nil, !paths.isEmpty, condition != .noAccount else { return }
        bringing = paths.count
        fetching = Task {
            for path in paths {
                guard !Task.isCancelled, running, journal.attention == nil else { break }
                do {
                    let content = try await store.fetch(path)
                    guard !Task.isCancelled, running, journal.attention == nil else {
                        if let content { try? FileManager.default.removeItem(at: content) }
                        break
                    }
                    bring(path, content)
                } catch {
                    late.insert(path)
                    var wait = retryAfter
                    if case .later(let seconds?) = error as? RemoteFailure { wait = seconds }
                    retry(in: wait)
                }
                bringing -= 1
                show()
            }
            guard !Task.isCancelled else { return }
            bringing = 0
            fetching = nil
            keep()
            await pass()
        }
    }

    private func bring(_ path: String, _ content: URL?) {
        guard let file = MirrorPath(path), let entry = journal.files[path] else {
            if let content { try? FileManager.default.removeItem(at: content) }
            return
        }
        if let content {
            take(file, RemoteFile(path: path, content: content, tag: entry.tag))
        } else {
            journal.files[path] = nil
            for mark in file.isBlob ? ["away", "want"] : [] {
                try? FileManager.default.removeItem(at: url(path).appendingPathExtension(mark))
            }
        }
    }

    // MARK: Small things

    private var outbox: URL { keeping.appending(path: "outbox") }
    private var journalFile: URL { keeping.appending(path: "journal.json") }
    private var mark: URL { folder.appending(path: ".mirror") }

    private var isOurs: Bool { readMark()?.id == journal.id }

    /// Whether the account in use is the one this folder goes to.
    private var isKnown: Bool { journal.attention == nil && told != nil && told == journal.account }

    /// The id of the journal the folder is with and, in another line, the account it goes to. The
    /// folder may outlive the journal, and must not go to anyone else by itself.
    private func readMark() -> (id: String, account: String?)? {
        guard let text = try? String(contentsOf: mark, encoding: .utf8) else { return nil }
        let lines = text.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        guard let id = lines.first else { return nil }
        return (id, lines.count > 1 && !lines[1].isEmpty ? lines[1] : nil)
    }

    private func writeMark() throws {
        let text = [journal.id, journal.account].compactMap { $0 }.joined(separator: "\n")
        try write(Data(text.utf8), to: mark)
    }

    /// Writes in the mark the account that is known now.
    private func noteAccount() {
        guard let there = readMark(), there.id == journal.id, there.account != journal.account else { return }
        do { try writeMark() } catch { problem = error.localizedDescription }
    }

    /// Knows nothing of what is in the folder: it is compared with the store from the start.
    private func adoptFolder(as account: String?) throws {
        let erased = journal.erased
        journal = Journal()
        journal.account = account
        journal.erased = erased
        if erased == true { journal.attention = .erased }
        try journal.write(journalFile)
        // Nothing says that the store of now has the big files the other one had. With another
        // mark the core offers them again.
        let root = folder.appending(path: "spaces")
        for name in FileManager.default.subpaths(atPath: root.path) ?? [] where name.hasSuffix(".away") {
            try FileManager.default.removeItem(at: root.appending(path: name))
        }
        try writeMark()
        if let told, let account, told != account { journal.attention = .otherAccount }
    }

    private func beginAgain() {
        guard again == nil else { return }
        again = Task {
            defer { again = nil }
            do {
                // A folder put back from a copy, or another one, says whose it is.
                try adoptFolder(as: readMark()?.account ?? journal.account)
                keep()
                forgetPending()
                guard running, journal.attention == nil, !Task.isCancelled else { return }
                try await store.start(self, fresh: true)
            } catch {
                problem = error.localizedDescription
                retry(in: retryAfter)
            }
            show()
        }
    }

    private func forgetPending() {
        saves = []
        deletes = []
        late = []
        refused = [:]
        isFull = false
        for path in staged.keys { unstage(path) }
    }

    private func retry(in seconds: TimeInterval) {
        guard retry == nil else { return }
        retry = Task {
            try? await Task.sleep(for: .seconds(seconds))
            guard !Task.isCancelled else { return }
            retry = nil
            late = []
            isFull = false
            await pass()
        }
    }

    private func unstage(_ path: String) {
        if let old = staged.removeValue(forKey: path) { try? FileManager.default.removeItem(at: old.copy) }
    }

    private func keep() {
        do { try journal.write(journalFile) } catch { problem = error.localizedDescription }
    }

    private func url(_ path: String) -> URL { folder.appending(path: path) }
    private func exists(_ url: URL) -> Bool { FileManager.default.fileExists(atPath: url.path) }

    private func local(_ path: MirrorPath) -> Local? {
        let all = try? FileManager.default.attributesOfItem(atPath: url(path.text).path)
        return all.flatMap { Local(path, $0) }
    }

    private func walk() throws -> [String: Local] {
        let root = folder.appending(path: "spaces").path
        guard let all = FileManager.default.enumerator(atPath: root) else { return [:] }
        var out: [String: Local] = [:]
        for case let name as String in all {
            guard let path = MirrorPath("spaces/" + name), let found = all.fileAttributes else { continue }
            out[path.text] = Local(path, found)
        }
        return out
    }

    /// Writes a whole file or none of it, under a name the core does not read until then.
    private func write(_ bytes: Data, to place: URL) throws {
        let temporary = place.deletingLastPathComponent().appending(path: ".\(UUID().uuidString).tmp")
        try FileManager.default.createDirectory(at: place.deletingLastPathComponent(), withIntermediateDirectories: true)
        try bytes.write(to: temporary)
        try rename(temporary, to: place)
    }

    private func place(_ content: URL, at place: URL) throws {
        let temporary = place.deletingLastPathComponent().appending(path: ".\(UUID().uuidString).tmp")
        try FileManager.default.createDirectory(at: place.deletingLastPathComponent(), withIntermediateDirectories: true)
        do {
            try FileManager.default.copyItem(at: content, to: temporary)
            // The core counts the age of a file from when it came.
            try FileManager.default.setAttributes([.modificationDate: Date()], ofItemAtPath: temporary.path)
        } catch {
            try? FileManager.default.removeItem(at: temporary)
            throw error
        }
        try rename(temporary, to: place)
    }

    private func rename(_ from: URL, to: URL) throws {
        guard Darwin.rename(from.path, to.path) != 0 else { return }
        let error = POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
        try? FileManager.default.removeItem(at: from)
        throw error
    }

    /// What the snapshots here cover, and whether the store has each as it is.
    private func cursors(_ files: [Local]) -> [(cursor: Cursor, sent: Bool)] {
        files.filter { $0.path.kind == .snapshot }.compactMap { file in
            guard let text = Cursor.text(of: url(file.path.text)) else { return nil }
            let entry = journal.files[file.path.text]
            let sent = entry?.size == file.size && entry?.modified == file.modified
            return (Cursor(text), sent)
        }
    }

    /// Whether the core removes this file because of that snapshot.
    private func isCovered(_ file: MirrorPath, _ entry: Journal.Entry, by cursor: Cursor, here: [Local]) -> Bool {
        switch file.kind {
        case .update(let device, let number, _):
            // It always leaves the last one of a device.
            cursor.covers(device, number) && here.contains {
                if case .update(device, let later, _) = $0.path.kind { later > number } else { false }
            }
        case .snapshot:
            entry.cursor.map { cursor.covers(Cursor($0)) } ?? false
        case .log, .key, .blob:
            false
        }
    }

    private func show() {
        let waiting = saves.count + deletes.count + refused.count + late.count
        let now: MirrorState =
            if !running {
                .off
            } else if let attention = journal.attention {
                .needsAttention(attention == .erased ? .erased : .otherAccount)
            } else if let problem {
                .needsAttention(.folder(problem))
            } else if condition == .noAccount {
                .noAccount
            } else if isFull {
                .quotaFull(waiting: max(waiting, 1))
            } else if condition == .offline {
                .offline(waiting: waiting)
            } else if !saves.isEmpty || !deletes.isEmpty || bringing > 0 || again != nil {
                .syncing(sending: saves.count + deletes.count, bringing: bringing)
            } else if let (_, why) = refused.first {
                .needsAttention(.refused(refused.count, why))
            } else {
                .idle(since: settled)
            }
        guard now != state else { return }
        state = now
        for watcher in watchers.values { watcher.yield(state) }
    }
}
