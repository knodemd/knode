import Foundation
import Observation

/// A space of this Mac that may go to a device.
struct DeviceSpace: Identifiable, Hashable, Sendable {
    var url: URL
    var name: String
    var icon: String?
    var id: URL { url }
    var title: String { icon.map { "\($0) \(name)" } ?? name }
}

/// Connecting a device with a QR, step by step. The link of the QR is a secret: it is held while it
/// shows, and never written anywhere.
@MainActor
@Observable
final class ConnectDeviceModel: Identifiable {
    enum Step: Equatable {
        case checking
        /// Something outside Knode is missing first.
        case blocked(DevicesHost)
        /// Which spaces go, and the first time who the person is.
        case choosing
        case preparing
        case code(link: String, until: Date)
        case asking(name: String, number: String)
        /// Approved, and the device has not taken the answer yet.
        case entering(name: String)
        case connected(name: String)
        /// The first recovery phrase, once the person has seen their device in.
        case phrase(SyncModel.NewPhrase)
        case ended(Ending)
    }

    enum Ending: Equatable {
        case expired, refused
        /// This Mac did not go into the notes of someone else.
        case notMine
        case failed(String)
    }

    /// Why a space cannot be chosen, or starts off.
    enum Note: Equatable {
        case isPrivate, shared, elsewhere(String)
    }

    private(set) var step = Step.checking
    private(set) var isBusy = false
    var errorMessage: String?
    var name = NSFullUserName()
    private(set) var chosen: Set<URL> = []
    private(set) var notes: [URL: Note] = [:]
    let spaces: [DeviceSpace]
    @ObservationIgnored let devices: DevicesModel
    /// Which spaces no agent may read. They start off.
    @ObservationIgnored private let findPrivate: @MainActor () async -> Set<URL>
    @ObservationIgnored private var pairing: String?
    @ObservationIgnored private var isClosed = false
    @ObservationIgnored private var hasStarted = false

    init(devices: DevicesModel, spaces: [DeviceSpace], findPrivate: @escaping @MainActor () async -> Set<URL> = { [] }) {
        self.devices = devices
        self.spaces = spaces
        self.findPrivate = findPrivate
    }

    private var client: any DevicesClient { devices.client }
    private var sync: SyncModel { devices.sync }

    /// Whether the person is new to the place where the devices meet, so it needs their name.
    var asksName: Bool { devices.host?.carrier == nil }
    var canContinue: Bool { !isBusy && (!asksName || SyncModel.trimmed(name) != nil) }
    var chosenSpaces: [DeviceSpace] { spaces.filter { chosen.contains($0.url) } }

    func canChoose(_ space: DeviceSpace) -> Bool {
        if case .elsewhere = notes[space.url] { false } else { true }
    }

    func choose(_ space: DeviceSpace, _ on: Bool) {
        guard canChoose(space) else { return }
        if on { chosen.insert(space.url) } else { chosen.remove(space.url) }
    }

    // MARK: Before the QR

    func start() async {
        guard !hasStarted else { return }
        hasStarted = true
        let hidden = await findPrivate()
        await sync.refresh()
        // Asking again may take seconds, and what fails is said when the code is made.
        if devices.host?.ready == true { step = .choosing } else { await check() }
        for space in spaces {
            let note = note(on: space, hidden: hidden)
            notes[space.url] = note
            if note == nil { chosen.insert(space.url) }
        }
    }

    /// Looks again at what the devices need to meet.
    func check() async {
        isBusy = true
        errorMessage = nil
        devices.errorMessage = nil
        await devices.checkHost()
        isBusy = false
        if let host = devices.host {
            step = host.isBlocked ? .blocked(host) : .choosing
        } else {
            step = .ended(.failed(devices.errorMessage ?? DevicesText.error(ServiceError.unavailable(""))))
        }
    }

    private func note(on space: DeviceSpace, hidden: Set<URL>) -> Note? {
        if let entry = sync.entry(for: space.url) {
            if entry.carrier != devices.host?.carrier {
                return .elsewhere(sync.carrier(entry.carrier).map(sync.placeName(of:)) ?? "")
            }
            if let role = entry.person, role != .owner { return .shared }
        }
        return hidden.contains(space.url) ? .isPrivate : nil
    }

    /// Gets everything ready and shows a QR: the first one, or a new one.
    func makeCode() async {
        guard step != .preparing else { return }
        step = .preparing
        errorMessage = nil
        do {
            var host = devices.host
            if host?.ready != true { host = try await devices.prepare(name: SyncModel.trimmed(name)) }
            guard !isClosed else { return }
            let made = try await client.connect(chosenSpaces.map(\.url), carrier: host?.carrier)
            guard !isClosed else {
                _ = try? await client.refuse(made.id)
                return
            }
            pairing = made.id
            guard let link = made.link else { throw ServiceError.badResponse("no link") }
            step = .code(link: link, until: Date(timeIntervalSince1970: TimeInterval(made.expiresAt)))
            await sync.refresh()
        } catch {
            guard !isClosed else { return }
            await devices.checkHost()
            if let host = devices.host, host.isBlocked {
                step = .blocked(host)
            } else {
                step = .choosing
                errorMessage = DevicesText.error(error)
            }
        }
    }

    // MARK: With the QR

    private var isPending: Bool {
        switch step {
        case .code, .asking, .entering: true
        default: false
        }
    }

    /// Asks how it goes, once.
    func look() async {
        guard isPending, !isBusy, let pairing else { return }
        do {
            let now = try await client.connecting(pairing)
            // The person may have answered meanwhile.
            if isPending, !isBusy, pairing == self.pairing { await take(now) }
        } catch let error as ServiceError where error.kind == "devices_not_connecting" {
            end(.failed(DevicesText.error(error)))
        } catch {
            // The service may be starting again: the next look says.
        }
    }

    func watch(every pause: Duration = .seconds(1)) async {
        while !Task.isCancelled {
            await look()
            try? await Task.sleep(for: pause)
        }
    }

    private func take(_ now: ConnectingDevice) async {
        let name = SyncModel.trimmed(now.name) ?? String(localized: "A device")
        switch now.state {
        case .waiting: break
        case .asking:
            guard let number = now.number else { return }
            step = .asking(name: name, number: number)
        case .approved:
            guard now.connected else { return step = .entering(name: name) }
            pairing = nil
            step = .connected(name: name)
            await sync.refresh()
            await devices.load()
        // Only the device that joins confirms.
        case .confirming: break
        case .refused: end(.refused)
        case .expired: end(.expired)
        case .failed: end(.failed(DevicesText.error(kind: now.errorKind, message: now.error)))
        }
    }

    private func end(_ how: Ending) {
        pairing = nil
        step = .ended(how)
    }

    /// The person says that both numbers are the same: the one on this screen goes with the answer.
    func approve() async {
        guard case .asking(_, let number) = step, let pairing, !isBusy else { return }
        isBusy = true
        errorMessage = nil
        do {
            let now = try await client.approve(pairing, number: number)
            isBusy = false
            await take(now)
        } catch {
            isBusy = false
            errorMessage = DevicesText.error(error)
        }
    }

    func refuse() async {
        guard case .asking = step, let pairing else { return }
        end(.refused)
        _ = try? await client.refuse(pairing)
    }

    /// What follows once the device is in: the phrase to keep, if there is one. False when nothing does.
    func goOn() -> Bool {
        guard case .connected = step, let phrase = sync.newPhrase else { return false }
        step = .phrase(phrase)
        return true
    }

    func keptPhrase() { sync.newPhrase = nil }

    /// The sheet closed, however it did. A QR nobody finished with stops working.
    func close() async {
        isClosed = true
        guard let pairing else { return }
        self.pairing = nil
        // Saying no after the yes changes nothing, so a device on its way in gets there.
        _ = try? await client.refuse(pairing)
    }
}

/// Bringing this Mac in with the code another device shows.
@MainActor
@Observable
final class JoinDeviceModel: Identifiable {
    enum Step: Equatable {
        case paste
        case asking(server: String, number: String)
        /// The other device said yes. Anyone can show a code of their own, so the person says whether
        /// these notes are theirs before anything changes here.
        case confirming(person: String, code: String?)
        case entering
        /// `missing` is how many spaces did not come.
        case connected(spaces: [URL], missing: Int)
        case ended(ConnectDeviceModel.Ending)
    }

    private(set) var step = Step.paste
    private(set) var isBusy = false
    var errorMessage: String?
    var link = ""
    @ObservationIgnored let devices: DevicesModel
    @ObservationIgnored private var pairing: String?
    @ObservationIgnored private var isClosed = false

    init(devices: DevicesModel) { self.devices = devices }

    private var client: any DevicesClient { devices.client }

    func join() async {
        guard let typed = SyncModel.trimmed(link), !isBusy else { return }
        isBusy = true
        errorMessage = nil
        defer { isBusy = false }
        do {
            let now = try await client.join(typed)
            link = ""
            guard !isClosed else {
                _ = try? await client.refuse(now.id)
                return
            }
            pairing = now.id
            await take(now)
        } catch {
            errorMessage = DevicesText.error(error)
        }
    }

    func look() async {
        guard let pairing, !isBusy else { return }
        do {
            let now = try await client.connecting(pairing)
            if pairing == self.pairing, !isBusy { await take(now) }
        } catch let error as ServiceError where error.kind == "devices_not_connecting" {
            end(.failed(DevicesText.error(error)))
        } catch {}
    }

    func watch(every pause: Duration = .seconds(1)) async {
        while !Task.isCancelled {
            await look()
            try? await Task.sleep(for: pause)
        }
    }

    private func take(_ now: ConnectingDevice) async {
        switch now.state {
        case .waiting: break
        case .asking:
            guard let number = now.number else { return }
            step = .asking(server: SyncModel.host(now.name ?? ""), number: number)
        case .confirming: step = .confirming(person: SyncModel.trimmed(now.person) ?? "", code: now.personCode)
        case .approved:
            guard now.connected else { return step = .entering }
            pairing = nil
            let spaces = now.spaces ?? []
            let here = spaces.compactMap(\.space).map { URL(filePath: $0, directoryHint: .isDirectory) }
            step = .connected(spaces: here, missing: spaces.count - here.count)
            for space in here { await devices.sync.didBring?(space) }
            await devices.sync.refresh()
            await devices.load()
        case .refused: end(.refused)
        case .expired: end(.expired)
        case .failed: end(.failed(DevicesText.error(kind: now.errorKind, message: now.error)))
        }
    }

    private func end(_ how: ConnectDeviceModel.Ending) {
        pairing = nil
        step = .ended(how)
    }

    /// These notes are of the person.
    func accept() async {
        guard case .confirming = step, let pairing, !isBusy else { return }
        isBusy = true
        errorMessage = nil
        do {
            let now = try await client.accept(pairing)
            isBusy = false
            await take(now)
        } catch {
            isBusy = false
            errorMessage = DevicesText.error(error)
        }
    }

    /// They are of someone else: nothing changes here.
    func refuse() async {
        guard case .confirming = step, let pairing else { return }
        end(.notMine)
        _ = try? await client.refuse(pairing)
    }

    func again() {
        errorMessage = nil
        step = .paste
    }

    /// The sheet closed: this Mac stops asking.
    func close() async {
        isClosed = true
        guard let pairing else { return }
        self.pairing = nil
        _ = try? await client.refuse(pairing)
    }
}
