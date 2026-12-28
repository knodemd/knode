import Foundation
import KnodeCloudMirror
import KnodeCore
import Observation

/// Sync on this Mac: which spaces go to other devices and how each is doing, the spaces that are
/// elsewhere, and what the person does about them. One for the whole app.
@MainActor
@Observable
final class SyncModel {
    enum State: Equatable {
        case loading, loaded, serviceStopped
    }

    /// What came of turning iCloud on.
    enum CloudStep: Equatable {
        case done
        /// There are spaces of this person in iCloud, and their phrase is not on this Mac.
        case needsPhrase
        case failed
    }

    /// The phrase of the person, to be written down.
    struct NewPhrase: Identifiable, Equatable {
        var phrase: String
        /// Whether it could not be left in iCloud Keychain, so only the person can keep it.
        var keychainFailed = false
        var id: String { phrase }
    }

    private(set) var state = State.loading
    private(set) var status = SyncStatus()
    /// What each carrier has, by its id, once asked.
    private(set) var carried: [String: [CarriedSpace]] = [:]
    /// Why a carrier did not say what it has.
    private(set) var carriedErrors: [String: String] = [:]
    private(set) var devices: [String: [SyncDevice]] = [:]
    private(set) var names: [String: String] = [:]
    private(set) var sharedNotes: [SharedNote] = []
    /// The servers that make links to notes, once asked.
    private(set) var sharesNotes: Set<String> = []
    /// The links that went on working when their server was removed, until the person has read it.
    var linksLeft = 0
    private(set) var isBusy = false
    /// After stopping everything: the server of this Mac is one the person runs, and goes on.
    private(set) var serverGoesOn = false
    var errorMessage: String?
    /// Whether deleting was refused because something is only there. The person may go on anyway.
    private(set) var wouldLose = false
    /// A phrase made now, that the person has not said they kept.
    var newPhrase: NewPhrase? {
        didSet {
            phraseToKeep = newPhrase != nil
            preferences?.set(phraseToKeep, forKey: Self.phraseToKeepKey)
        }
    }
    /// Whether the person has a phrase they have not said they kept, also one of an earlier launch.
    private(set) var phraseToKeep = false

    let cloud: CloudSync
    @ObservationIgnored let client: any SyncClient
    /// Where a space brought from elsewhere goes.
    @ObservationIgnored var spacesFolder: @MainActor () -> URL = { FileManager.default.homeDirectoryForCurrentUser.appending(path: "Knode", directoryHint: .isDirectory) }
    /// Runs once a space was brought to this Mac, to list it.
    @ObservationIgnored var didBring: (@MainActor (URL) async -> Void)?
    @ObservationIgnored private var watching: Task<Void, Never>?
    @ObservationIgnored private var cloudStarted = false
    /// Where it is remembered that the person stopped iCloud on this Mac.
    @ObservationIgnored private let preferences: UserDefaults?
    private static let stoppedKey = "KnodeCloudStoppedHere"
    private static let phraseToKeepKey = "KnodePhraseToKeep"
    /// Where the devices meet when that is this Mac, which stops with everything else.
    @ObservationIgnored weak var hosting: DevicesModel?

    init(client: any SyncClient = ServiceSync(), cloud: CloudSync, preferences: UserDefaults? = nil) {
        self.client = client
        self.cloud = cloud
        self.preferences = preferences
        phraseToKeep = preferences?.bool(forKey: Self.phraseToKeepKey) == true
    }

    // MARK: What there is

    var cloudCarrier: SyncCarrier? {
        status.carriers.first { !$0.isServer && Self.same($0.path, cloud.folder) }
    }

    var servers: [SyncCarrier] { status.carriers.filter(\.isServer) }
    var folders: [SyncCarrier] { status.carriers.filter { !$0.isServer && $0.id != cloudCarrier?.id } }
    var isSetUp: Bool { !status.carriers.isEmpty }

    func entry(for url: URL?) -> SyncedSpace? {
        guard let url else { return nil }
        return status.spaces.first { Self.same($0.space, url) }
    }

    func carrier(_ id: String?) -> SyncCarrier? { status.carriers.first { $0.id == id } }

    /// The server a space goes through: only there can it have people.
    func server(for url: URL?) -> SyncCarrier? {
        entry(for: url).flatMap { carrier($0.carrier) }.flatMap { $0.isServer ? $0 : nil }
    }

    /// Where a space goes when it is turned on: the way the others go already.
    var usualPlace: SyncCarrier? {
        cloudCarrier ?? servers.first { $0.id == hosting?.host?.carrier } ?? servers.first ?? folders.first
    }

    func goesThroughCloud(_ space: SyncedSpace) -> Bool { cloudCarrier != nil && space.carrier == cloudCarrier?.id }

    /// Whether the person may only read a space.
    func isReadOnly(_ url: URL?) -> Bool { entry(for: url)?.person == .reader }

    func sign(for url: URL?) -> SyncSign? { entry(for: url).map(sign(of:)) }

    func sign(of space: SyncedSpace) -> SyncSign {
        SyncText.sign(of: space, carrier: carrier(space.carrier), cloud: goesThroughCloud(space) ? cloud : nil)
    }

    /// The spaces of the person that are on their other devices or a server and not here, and the
    /// invitations that wait for an answer.
    var elsewhere: [CarriedSpace] {
        status.carriers.flatMap { carried[$0.id] ?? [] }.filter { $0.space == nil && $0.error == nil }
    }

    func placeName(of carrier: SyncCarrier) -> String {
        if carrier.id == cloudCarrier?.id { return "iCloud" }
        if carrier.isServer { return Self.host(carrier.url ?? "") }
        return (carrier.path ?? "").replacing(NSHomeDirectory(), with: "~")
    }

    /// An address without its scheme, as people say it.
    static func host(_ address: String) -> String {
        address.replacing(/^https?:\/\//, with: "").trimmingCharacters(in: CharacterSet(charactersIn: "/"))
    }

    static func same(_ path: String?, _ url: URL) -> Bool {
        guard let path else { return false }
        func real(_ url: URL) -> String {
            url.standardizedFileURL.resolvingSymlinksInPath().path(percentEncoded: false).trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        }
        return real(URL(filePath: path)) == real(url)
    }

    // MARK: Keeping up

    /// Follows sync for the life of the app: often once something syncs, seldom before.
    func start(every pause: Duration = .seconds(3)) {
        guard watching == nil else { return }
        watching = Task { [weak self] in
            while !Task.isCancelled {
                await self?.refresh()
                let idle = self?.isSetUp != true
                try? await Task.sleep(for: idle ? pause * 4 : pause)
            }
        }
    }

    func refresh() async {
        do {
            take(try await client.status())
            if state == .serviceStopped { errorMessage = nil }
            state = .loaded
        } catch let error as ServiceError where error.meansNotRunning {
            // What was known of each space stays, such as that it can only be read.
            state = .serviceStopped
        } catch let error as ServiceError where error.isMethodNotFound {
            state = .loaded
        } catch {
            state = .loaded
            errorMessage = SyncText.error(error)
        }
    }

    private func take(_ new: SyncStatus) {
        let servers = Set(self.servers.map(\.id))
        if status != new { status = new }
        if Set(self.servers.map(\.id)) != servers { Task { await loadSharedNotes() } }
        if cloudCarrier != nil, !cloudStarted, cloud.isOffered {
            cloudStarted = true
            Task { do { try await cloud.start() } catch { cloudStarted = false } }
        }
    }

    /// Asks every carrier what it has. A server that does not answer keeps no other from saying it.
    func refreshCarried() async {
        for carrier in status.carriers {
            do {
                let found = try await client.spaces(of: carrier.id)
                if carried[carrier.id] != found { carried[carrier.id] = found }
                carriedErrors[carrier.id] = nil
            } catch {
                carriedErrors[carrier.id] = SyncText.error(error)
            }
        }
    }

    /// Reads what the Sync settings show beyond the state: spaces elsewhere, devices and names.
    func loadDetails() async {
        await refresh()
        await joinWithKeptPhrase()
        await refreshCarried()
        for server in servers {
            if let found = try? await client.devices(of: server.id) { devices[server.id] = found }
            if let name = try? await client.name(nil, in: server.id) { names[server.id] = name }
        }
        await loadSharedNotes()
    }

    func loadSharedNotes() async {
        var found: [SharedNote] = []
        var offering: Set<String> = []
        for server in servers {
            guard let notes = try? await client.sharedNotes(of: server.id) else { continue }
            offering.insert(server.id)
            found += notes
        }
        if sharedNotes != found { sharedNotes = found }
        if sharesNotes != offering { sharesNotes = offering }
    }

    /// Follows the details while they are on screen.
    func watchDetails(every pause: Duration = .seconds(10)) async {
        while !Task.isCancelled {
            await loadDetails()
            try? await Task.sleep(for: pause)
        }
    }

    // MARK: iCloud

    /// On a Mac where nothing syncs yet, and whose iCloud Keychain has the phrase of another
    /// device: joins, so its spaces can be offered by name. It sends and brings no space.
    private func joinWithKeptPhrase() async {
        guard state == .loaded, status.carriers.isEmpty, status.error == nil, cloud.isOffered, !isBusy,
              preferences?.bool(forKey: Self.stoppedKey) != true, let kept = try? cloud.phrases.phrase() else { return }
        do {
            try await cloud.start()
            cloudStarted = true
            await cloud.syncNow()
            guard cloud.holdsSpaces else { return }
            take(try await client.join(.folder(cloud.folder), phrase: kept))
        } catch {
            errorMessage = SyncText.error(error)
        }
    }

    /// Sends a space to the other devices of the person through iCloud, setting iCloud up the first
    /// time. `phrase` is one the person typed; `apart` starts anew although there are spaces in
    /// iCloud this Mac cannot open.
    func turnOnCloud(for space: URL?, phrase typed: String? = nil, apart: Bool = false) async -> CloudStep {
        var step = CloudStep.done
        let done = await perform {
            if self.cloudCarrier == nil { step = try await self.setUpCloud(typed: typed, apart: apart) }
            guard step == .done, let space, let carrier = self.cloudCarrier else { return }
            self.take(try await self.client.add(space, to: carrier.id))
        }
        return done ? step : .failed
    }

    private func setUpCloud(typed: String?, apart: Bool) async throws -> CloudStep {
        try await cloud.start()
        cloudStarted = true
        preferences?.removeObject(forKey: Self.stoppedKey)
        // What is in iCloud is needed first: whether this person has spaces there already.
        await cloud.syncNow()
        if let problem = cloud.problem { throw SyncFailure.cloud(problem) }
        if cloud.waitingOffline != nil { throw SyncFailure.cloudNeedsConnection }
        let kept = try? cloud.phrases.phrase()
        if isSetUp {
            let own = try await client.phrase()
            if let kept, kept != own { throw SyncFailure.anotherPhrase }
            take(try await client.setUp(.folder(cloud.folder), name: nil, invite: nil).status)
            keep(own, isNew: false)
            return .done
        }
        let typed = try typed.map(RecoveryPhrase.read)
        // The one that stayed here when everything stopped.
        let own = status.phraseKept == true ? try await client.phrase() : nil
        if let own, let kept, own != kept { throw SyncFailure.anotherPhrase }
        if let phrase = typed ?? kept ?? own {
            take(try await client.join(.folder(cloud.folder), phrase: phrase))
            if typed != nil, cloud.holdsSpaces, let carrier = cloudCarrier {
                let found = try await client.spaces(of: carrier.id)
                guard found.contains(where: { $0.error == nil }) else {
                    // A phrase that opens nothing does not stay, unless it was here before.
                    take(own == nil ? try await client.stop() : try await client.removeCarrier(carrier.id))
                    throw SyncFailure.phraseOpensNothing
                }
                carried[carrier.id] = found
                keep(phrase, isNew: false)
            } else if kept == nil {
                keep(phrase, isNew: false)
            }
            return .done
        }
        if cloud.holdsSpaces, !apart { return .needsPhrase }
        let made = try await client.setUp(.folder(cloud.folder), name: nil, invite: nil)
        take(made.status)
        if let phrase = made.phrase { keep(phrase, isNew: true) }
        return .done
    }

    /// Leaves the phrase in iCloud Keychain. When it cannot, the person has to keep it.
    private func keep(_ phrase: String, isNew: Bool) {
        do {
            try cloud.phrases.save(phrase)
        } catch {
            if isNew { newPhrase = NewPhrase(phrase: phrase, keychainFailed: true) }
        }
    }

    func startCloudAgain() async {
        await perform { try await self.cloud.startAgain() }
    }

    // MARK: Servers and folders

    /// Uses a server or a folder: with a phrase, as the person it belongs to; without, as the
    /// person of this Mac, or a new one the first time.
    @discardableResult
    func use(_ place: CarrierPlace, name: String? = nil, invite: String? = nil, phrase: String? = nil) async -> Bool {
        await perform {
            do {
                if let phrase {
                    self.take(try await self.client.join(place, phrase: try RecoveryPhrase.read(phrase)))
                } else {
                    let made = try await self.client.setUp(place, name: Self.trimmed(name), invite: Self.trimmed(invite))
                    self.take(made.status)
                    if let phrase = made.phrase { self.newPhrase = NewPhrase(phrase: phrase) }
                }
            } catch let error as ServiceError where error.kind == "sync_unreachable" {
                throw SyncFailure.placeUnreachable
            }
            await self.refreshCarried()
        }
    }

    @discardableResult
    func add(_ space: URL, to carrier: String) async -> Bool {
        await perform { self.take(try await self.client.add(space, to: carrier)) }
    }

    /// Stops syncing a space. Its notes stay here and where they were.
    @discardableResult
    func remove(_ space: URL) async -> Bool {
        await perform {
            self.take(try await self.client.remove(space))
            await self.refreshCarried()
        }
    }

    @discardableResult
    func removeCarrier(_ carrier: SyncCarrier, endingLinks: Bool = false) async -> Bool {
        let isCloud = carrier.id == cloudCarrier?.id
        return await perform {
            if endingLinks { try await self.endLinks(on: [carrier.id]) }
            let left = try await self.client.removeCarrier(carrier.id)
            self.take(left)
            self.linksLeft += left.linksLeft ?? 0
            if isCloud { await self.stopCloud() }
            self.forget(carrier.id)
        }
    }

    @discardableResult
    func stopEverything(endingLinks: Bool = false) async -> Bool {
        serverGoesOn = false
        if hosting?.host == nil { await hosting?.checkHost() }
        return await perform {
            if endingLinks { try await self.endLinks(on: self.status.carriers.filter { $0.links ?? 0 > 0 }.map(\.id)) }
            let left = try await self.client.stop()
            self.take(left)
            self.linksLeft += left.linksLeft ?? 0
            await self.stopCloud()
            self.carried = [:]
            self.devices = [:]
            self.names = [:]
            self.sharedNotes = []
            self.newPhrase = nil
            // Last, so this Mac could still tell it that it goes.
            if let hosting = self.hosting, hosting.isHost { self.serverGoesOn = try await !hosting.stopHost() }
        }
    }

    @discardableResult
    func deleteAccount(on carrier: SyncCarrier, anyway: Bool = false) async -> Bool {
        await perform {
            do {
                self.take(try await self.client.deleteAccount(carrier.id, anyway: anyway))
            } catch let error as ServiceError where error.kind == "team_owns_shared" {
                throw await self.ownedWithOthers(on: carrier, error)
            }
            self.forget(carrier.id)
        }
    }

    /// Names the spaces that keep an account from being deleted.
    private func ownedWithOthers(on carrier: SyncCarrier, _ error: ServiceError) async -> any Error {
        var names: [String] = []
        for space in status.spaces where space.carrier == carrier.id && space.person == .owner {
            let team = try? await client.people(in: space.url)
            if (team?.people.count ?? 0) > 1 { names.append(name(of: space)) }
        }
        guard !names.isEmpty else { return error }
        return SyncFailure.cloud(String(localized: "You own spaces with other people: \(names.formatted(.list(type: .and))). Make someone else the owner of each one, or delete it, and try again."))
    }

    @discardableResult
    func deleteSpace(_ space: URL, typed name: String, anyway: Bool = false) async -> Bool {
        await perform { self.take(try await self.client.deleteSpace(space, name: name, anyway: anyway)) }
    }

    @discardableResult
    func leave(_ space: URL) async -> Bool {
        await perform { self.take(try await self.client.leave(space)) }
    }

    private func forget(_ carrier: String) {
        carried[carrier] = nil
        carriedErrors[carrier] = nil
        devices[carrier] = nil
        names[carrier] = nil
        sharedNotes.removeAll { $0.carrier == carrier }
    }

    private func stopCloud() async {
        await cloud.stop()
        cloudStarted = false
        preferences?.set(true, forKey: Self.stoppedKey)
    }

    // MARK: Spaces elsewhere

    /// Brings a space of the person to this Mac and lists it. Its notes come after.
    @discardableResult
    func bring(_ space: CarriedSpace) async -> URL? {
        let folder = spacesFolder()
        let url = Self.place(for: space.name, in: folder)
        let done = await perform {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            self.take(try await self.client.bring(space.id, from: space.carrier, to: url))
            await self.refreshCarried()
        }
        guard done else { return nil }
        await didBring?(url)
        return url
    }

    /// A package for a space with this name that is not there yet. Others write the name, so the
    /// core makes it safe.
    static func place(for name: String, in folder: URL) -> URL {
        let file = packageName(name: name)
        let base = file.hasSuffix(".knode") ? String(file.dropLast(6)) : file
        var url = folder.appending(path: "\(base).knode", directoryHint: .isDirectory)
        var number = 2
        while FileManager.default.fileExists(atPath: url.path(percentEncoded: false)) {
            url = folder.appending(path: "\(base) \(number).knode", directoryHint: .isDirectory)
            number += 1
        }
        return url
    }

    // MARK: The person

    func phrase() async -> String? {
        var phrase: String?
        await perform { phrase = try await self.client.phrase() }
        return phrase
    }

    func rename(to name: String, in carrier: String) async {
        guard let name = Self.trimmed(name) else { return }
        await perform { self.names[carrier] = try await self.client.name(name, in: carrier) }
    }

    func signOut(_ device: SyncDevice, of carrier: String) async {
        await perform { self.devices[carrier] = try await self.client.signOut(device.id, of: carrier) }
    }

    func syncNow() async {
        await perform { self.take(try await self.client.syncNow()) }
        if cloudCarrier != nil { await cloud.syncNow() }
    }

    /// The person was told of these copies of notes erased on another device.
    func keptSeen(_ notes: [Node.ID], in space: URL) async {
        await perform { self.take(try await self.client.keptSeen(notes, in: space)) }
    }

    // MARK: Read-only links

    func share(_ note: Node.ID, in space: URL, days: Int?, through carrier: String) async -> NewNoteLink? {
        var link: NewNoteLink?
        await perform {
            link = try await self.client.share(note, in: space, seconds: days.map { Int64($0) * 86400 }, through: carrier)
        }
        await loadSharedNotes()
        return link
    }

    /// The links this Mac made to a space, a project or a note of it.
    func links(of space: URL) -> [SharedNote] {
        let path = space.resolvingSymlinksInPath().path
        return sharedNotes.filter { $0.space.map { URL(filePath: $0).resolvingSymlinksInPath().path } == path }
    }

    func previewLink(to space: URL, project: Node.ID?, everything: Bool) async -> SpaceLinkContents? {
        var contents: SpaceLinkContents?
        await perform { contents = try await self.client.previewLink(to: space, project: project, everything: everything) }
        return contents
    }

    /// Makes a link that shows what the person saw in `contents`, and nothing else: it is refused if that changed.
    func share(_ space: URL, project: Node.ID?, everything: Bool, contents: SpaceLinkContents, days: Int?, through carrier: String) async -> NewNoteLink? {
        var link: NewNoteLink?
        await perform {
            link = try await self.client.share(space, project: project, everything: everything, digest: contents.digest, seconds: days.map { Int64($0) * 86400 }, through: carrier)
        }
        await loadSharedNotes()
        return link
    }

    /// The links this Mac made that show a note.
    func links(showing note: Node.ID, in space: URL) async -> [SharedNote] { (try? await client.links(showing: note, in: space)) ?? [] }

    func hasOthers(in space: URL) async -> Bool { (try? await client.people(in: space))?.people.contains { !$0.you } == true }

    /// Ends several links. What cannot end now is said, and stays in the list.
    func stopSharing(_ links: [SharedNote]) async -> Bool {
        let done = await perform { for link in links { _ = try await self.client.stopSharing(link.id, of: link.carrier) } }
        await loadSharedNotes()
        return done
    }

    /// How many links made on this Mac work on its servers, as far as it knows.
    var linksWorking: Int { status.carriers.reduce(0) { $0 + ($1.links ?? 0) } }

    /// Ends the links made on this Mac, before their servers go. It fails with the first that does not end.
    private func endLinks(on carriers: [String]) async throws {
        for carrier in carriers {
            // Only those made here have a title.
            for link in try await client.sharedNotes(of: carrier) where link.title != nil && link.over != "ended" {
                _ = try await client.stopSharing(link.id, of: carrier)
            }
        }
    }

    func cloudStorage(of space: URL) async -> CloudStorage? { try? await client.cloudStorage(of: space) }

    func stopSharing(_ note: SharedNote) async {
        await perform {
            _ = try await self.client.stopSharing(note.id, of: note.carrier)
            await self.loadSharedNotes()
        }
    }

    /// Takes the status a call of another model answered with.
    func changed() async {
        await refresh()
        await refreshCarried()
    }

    func name(of space: SyncedSpace) -> String {
        SpaceManifest.name(at: space.url) ?? space.url.deletingPathExtension().lastPathComponent
    }

    @discardableResult
    private func perform(_ work: @escaping () async throws -> Void) async -> Bool {
        isBusy = true
        errorMessage = nil
        wouldLose = false
        defer { isBusy = false }
        do {
            try await work()
            return true
        } catch let error as ServiceError where error.meansNotRunning {
            state = .serviceStopped
            errorMessage = SyncText.error(error)
        } catch {
            errorMessage = SyncText.error(error)
            wouldLose = ["team_files_missing", "team_spaces_missing"].contains((error as? ServiceError)?.kind)
        }
        return false
    }

    static func trimmed(_ text: String?) -> String? {
        let text = text?.trimmingCharacters(in: .whitespacesAndNewlines)
        return text?.isEmpty == false ? text : nil
    }
}

extension ServiceError {
    /// The stable `data.kind` of an error of the service.
    var kind: String? {
        if case .remote(_, let kind, _, _) = self { kind } else { nil }
    }
}
