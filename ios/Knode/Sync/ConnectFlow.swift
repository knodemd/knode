import Foundation
import KnodeCore
import Observation

/// Connecting this device with the code that another device of the person shows: read it, compare a
/// number, and bring the spaces the person chose there.
@MainActor
@Observable
final class ConnectFlow {
    enum Step: Equatable {
        case scan
        /// Which computer it is, before anything is asked.
        case confirm(host: String)
        case asking
        case compare(number: String)
        /// The other device said yes. Nothing is kept until the person says that these notes are theirs:
        /// the code may have been of someone else. Anyone can choose a name, so `code` says which account
        /// it is, as the other device shows it.
        case who(name: String, code: String)
        case joining
        case joined
        case failed(SyncProblem)
    }

    /// A space the person chose on the other device.
    struct Coming: Identifiable, Equatable {
        enum State: Equatable { case waiting, coming, here, failed(SyncProblem) }
        var id: String
        var name: String?
        var state = State.waiting
        /// Whether it did not come because the other device, or the line, was away.
        var isAway: Bool { if case .failed(let problem) = state { problem.isAway } else { false } }
    }

    private(set) var step = Step.scan
    private(set) var coming: [Coming] = []
    /// Whose notes these are.
    private(set) var name = ""

    /// How long a space the other device has not sent yet is waited for, and how many times.
    static var pause = Duration.seconds(2)
    private static let tries = 5

    private let app: AppModel
    private var sync: SyncCenter { app.sync }
    /// Only until it is used: whoever has it can ask to come in.
    @ObservationIgnored private var code: String?
    @ObservationIgnored private var host = ""
    /// Of the code that was read. The core takes no answer of another one.
    @ObservationIgnored private var account = ""
    @ObservationIgnored private var connection: (any DeviceConnectionProtocol)?
    /// The answer of the other device, which comes once, until this device has joined.
    @ObservationIgnored private var person: ConnectedPerson?
    @ObservationIgnored private var carrier: SyncCarrierInfo?
    @ObservationIgnored private var isBringing = false
    /// The app came back while some were on their way: those that failed before are tried again.
    @ObservationIgnored private var again = false
    /// Tells an answer that nobody waits for any more.
    @ObservationIgnored private var turn = 0

    init(app: AppModel) { self.app = app }

    /// Whether the person said that the notes are theirs: from then on nothing is asked again.
    var isIn: Bool {
        if case .who = step { return false }
        return person != nil || step == .joining || step == .joined
    }
    /// Whether the same code, or the answer that came, is still good.
    var canTryAgain: Bool { person != nil || code != nil }
    var isDone: Bool { !coming.contains { $0.state == .waiting || $0.state == .coming } }
    var here: [String] { coming.filter { $0.state == .here }.map(\.id) }

    /// `asks` stops at the screen that says which computer it is, for a code the person did not
    /// point the camera of this screen at.
    func read(_ code: String, asks: Bool) {
        guard !isIn else { return }
        stop()
        do {
            let read = try sync.readCode(code)
            (host, account) = (read.host, read.account)
            self.code = code
            if asks { step = .confirm(host: host) } else { goOn() }
        } catch { step = .failed(SyncProblem(error)) }
    }

    /// Whether the text of a QR is a code of Knode, of this version or a newer one.
    func isCode(_ text: String) -> Bool {
        do { _ = try sync.readCode(text) } catch { return SyncProblem(error).code != "devices_not_a_link" }
        return true
    }

    func goOn() {
        guard let code, !isIn else { return }
        turn += 1
        let turn = turn
        step = .asking
        Task {
            do {
                let connection = try await sync.askToConnect(code)
                guard turn == self.turn else { return connection.cancel() }
                self.connection = connection
                self.code = nil
                step = .compare(number: connection.number())
                let person = try await sync.answer(to: connection)
                guard turn == self.turn else { return }
                self.connection = nil
                self.person = person
                if sync.isMe(person) { await join() } else { step = .who(name: person.name, code: Self.groups(of: account)) }
            } catch {
                guard turn == self.turn else { return }
                connection = nil
                fail(error)
            }
        }
    }

    /// The part of an account that people compare, as `account_code` of the core writes it.
    static func groups(of account: String) -> String {
        let letters = Array(account.prefix(16))
        return stride(from: 0, to: letters.count, by: 4).map { String(letters[$0 ..< min($0 + 4, letters.count)]) }.joined(separator: "-")
    }

    /// These notes are the person's.
    func itIsMe() { if case .who = step { Task { await join() } } }

    func tryAgain() {
        if person != nil { Task { await join() } } else if code != nil { goOn() } else { cancel() }
    }

    /// Back to the camera, with nothing kept. An answer that comes later is thrown away.
    func cancel() {
        guard !isIn else { return }
        stop()
        step = .scan
    }

    /// The screen is gone. What is on its way goes on coming.
    func close() { if !isIn { cancel() } }

    private func stop() {
        turn += 1
        code = nil
        person = nil
        connection?.cancel()
        connection = nil
    }

    private func fail(_ error: any Error) {
        let problem = SyncProblem(error)
        // Only a server that did not answer has not seen the code.
        if !problem.isOffline { code = nil }
        step = .failed(problem.isOffline ? .macAway(host) : problem)
    }

    private func join() async {
        guard let person, step != .joining else { return }
        step = .joining
        do {
            let carrier = try await sync.join(person)
            self.carrier = carrier
            name = person.name
            coming = person.spaces.map { Coming(id: $0, name: sync.carriedName(of: $0, on: carrier)) }
            self.person = nil
            if !app.library.settings.hasPerson { app.setPerson(name) }
            step = .joined
            await bring()
        } catch {
            // Another person, or an account that is not there: the same answer never helps.
            if !SyncProblem(error).isOffline { self.person = nil }
            fail(error)
        }
    }

    /// Brings what is not here, one space after another. One that fails keeps no other waiting.
    func bring() async {
        guard !coming.isEmpty else { return }
        await app.keepGoing(String(localized: "Bringing your notes"), how: { [self] in step(fraction, coming.first { $0.state == .coming }) }) { [self] in
            repeat {
                again = false
                await bringAll()
            } while again && coming.contains { $0.isAway }
            return here.count == coming.count
        }
    }

    /// How far everything that was chosen is, and the space it is at.
    var fraction: Double {
        let parts = coming.map { space -> Double in
            switch space.state {
            case .here: 1
            case .coming: (sync.progress[space.id]?.fraction ?? 0) * 0.95
            case .waiting, .failed: 0
            }
        }
        return parts.reduce(0, +) / Double(max(parts.count, 1))
    }

    private func step(_ fraction: Double, _ space: Coming?) -> ContinuedStep {
        ContinuedStep(fraction: fraction, detail: space?.name ?? "Knode", mark: space.flatMap { sync.progress[$0.id]?.mark } ?? 0)
    }

    private func bringAll() async {
        guard let carrier, !isBringing else { return }
        isBringing = true
        for index in coming.indices where coming[index].state != .here { coming[index].state = .waiting }
        for index in coming.indices where coming[index].state != .here {
            coming[index].state = .coming
            let id = coming[index].id
            do {
                try await bring(id, from: carrier)
                coming[index].state = .here
            } catch {
                let problem = SyncProblem(error)
                coming[index].state = .failed(problem.isOffline ? .macAway(host) : problem)
            }
            coming[index].name = sync.carriedName(of: id, on: carrier)
            app.reloadSpaces()
        }
        isBringing = false
    }

    private func bring(_ id: String, from carrier: SyncCarrierInfo) async throws {
        for turn in 1...Self.tries {
            do { return try await sync.bringChosen(id, from: carrier) } catch {
                guard SyncProblem(error).code == "devices_no_space", turn < Self.tries else { throw error }
                try await Task.sleep(for: Self.pause)
            }
        }
    }

    /// The app is in front again. iOS stops its calls when it leaves the screen, so what failed for
    /// that goes on by itself.
    func comeBack() async {
        if person != nil, case .failed(let problem) = step, problem.isAway { return tryAgain() }
        guard !isBringing else { again = true; return }
        guard step == .joined, coming.contains(where: \.isAway) else { return }
        await sync.becomeActive()
        await bring()
    }
}
