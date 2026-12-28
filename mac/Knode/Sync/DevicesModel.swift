import Foundation
import Observation

/// The devices of the person and where they meet. One for the whole app, beside `SyncModel`.
@MainActor
@Observable
final class DevicesModel {
    private(set) var host: DevicesHost?
    private(set) var list: DeviceList?
    private(set) var isBusy = false
    /// Whether what a device needs to be connected is being looked at again.
    private(set) var isChecking = false
    var errorMessage: String?

    @ObservationIgnored let client: any DevicesClient
    @ObservationIgnored let sync: SyncModel
    /// Getting ready goes on although the sheet that asked for it closes, so what it brings, such
    /// as the first recovery phrase, is never lost.
    @ObservationIgnored private var starting: Task<DevicesHost, any Error>?

    init(client: any DevicesClient = ServiceDevices(), sync: SyncModel) {
        self.client = client
        self.sync = sync
        sync.hosting = self
    }

    /// Whether the devices meet on this Mac.
    var isHost: Bool { host?.isThisMac == true }

    // MARK: Reading

    func load() async {
        // The place may take seconds to answer: the list does not wait for it.
        async let checked: Void = checkHost(quietly: true)
        await loadList()
        await checked
    }

    private func loadList() async {
        do {
            let found = try await client.list()
            if list != found { list = found }
        } catch let error as ServiceError where error.meansNotRunning {
            // `SyncModel` says so for the whole pane.
        } catch {
            errorMessage = DevicesText.error(error)
        }
    }

    /// Asks where the devices meet. What it said before stays when it cannot be asked.
    func checkHost(quietly: Bool = false) async {
        if !quietly { isChecking = true }
        defer { if !quietly { isChecking = false } }
        do {
            let found = try await client.host()
            if host != found { host = found }
        } catch let error as ServiceError where error.meansNotRunning {
        } catch {
            errorMessage = DevicesText.error(error)
        }
    }

    /// Follows them while they are on screen.
    func watch(every pause: Duration = .seconds(10)) async {
        while !Task.isCancelled {
            await load()
            try? await Task.sleep(for: pause)
        }
    }

    // MARK: Where they meet

    /// Gets the place where the devices meet ready, or waits for it when that goes on already.
    func prepare(name: String?, phrase: String? = nil) async throws -> DevicesHost {
        if let starting { return try await starting.value }
        let task = Task { [client] in
            defer { starting = nil }
            let started = try await client.startHost(name: name, phrase: phrase)
            host = started.host
            if let phrase = started.phrase { sync.newPhrase = .init(phrase: phrase) }
            await sync.refresh()
            return started.host
        }
        starting = task
        return try await task.value
    }

    /// Tries again to run the place where the devices meet on this Mac.
    func startAgain() async {
        await perform { _ = try await self.prepare(name: nil) }
    }

    /// Empties the place on this Mac, so that it can start again without the phrase.
    func clearHost() async throws { host = try await client.clearHost() }

    /// Stops being where the devices meet. False when the person runs it themselves, so it goes on.
    func stopHost() async throws -> Bool {
        defer { list = nil }
        do {
            host = try await client.stopHost()
            return true
        } catch let error as ServiceError where error.kind == "devices_host_external" {
            return false
        }
    }

    // MARK: The list

    func remove(_ device: DeviceList.Device) async {
        await perform { self.list = try await self.client.remove(device.id) }
    }

    @discardableResult
    func rename(_ device: DeviceList.Device, to name: String) async -> Bool {
        guard let name = SyncModel.trimmed(name), name != device.name else { return true }
        return await perform { self.list = try await self.client.rename(device.id, to: name) }
    }

    @discardableResult
    private func perform(_ work: @escaping () async throws -> Void) async -> Bool {
        isBusy = true
        errorMessage = nil
        defer { isBusy = false }
        do {
            try await work()
            return true
        } catch {
            errorMessage = DevicesText.error(error)
            return false
        }
    }
}
