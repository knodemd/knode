import Foundation
import Observation

/// Opening the link of an invitation, step by step. The link is a secret: it is held here while it
/// is needed, and never written anywhere.
@MainActor
@Observable
final class OpenInviteModel: Identifiable {
    enum Step: Equatable {
        /// The person pastes the link.
        case paste
        /// This Mac does not use the server of the link yet: a name is needed to go in.
        case newServer(String)
        case invited(Invited, server: String)
        /// Their first recovery phrase, before anything else.
        case phrase(String)
        case waiting
        /// Someone of the space said no.
        case refused
        case ready(CarriedSpace)
        case brought(URL)
    }

    private(set) var step = Step.paste
    private(set) var isBusy = false
    var errorMessage: String?
    var link: String
    var name = ""

    @ObservationIgnored let sync: SyncModel
    /// The space of the invitation, once accepted.
    @ObservationIgnored private var space: String?

    init(link: String = "", sync: SyncModel) {
        self.link = link
        self.sync = sync
    }

    /// The link in a `knode:` address, which the system opens, or in the text pasted.
    static func link(in text: String) -> String? {
        var text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.lowercased().hasPrefix("knode:") {
            text = String(text.dropFirst("knode:".count))
            if !text.contains("://") {
                text = "https://" + text.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            }
        }
        return text.contains("/i/") && text.contains("#") ? text : nil
    }

    func look() async {
        guard let link = Self.link(in: link) else {
            errorMessage = String(localized: "This is not the whole link of an invitation. Copy all of it, also what follows the #.")
            return
        }
        self.link = link
        await perform {
            let look = try await self.sync.client.look(at: link)
            if let invited = look.invited {
                self.step = .invited(invited, server: SyncModel.host(look.server))
            } else {
                self.step = .newServer(SyncModel.host(look.server))
            }
        }
    }

    func accept() async {
        let name: String?
        if case .newServer = step {
            guard let typed = SyncModel.trimmed(self.name) else { return }
            name = typed
        } else {
            name = nil
        }
        await perform {
            let accepted = try await self.sync.client.accept(self.link, name: name)
            self.space = accepted.invited.space
            self.link = ""
            await self.sync.refresh()
            if let phrase = accepted.phrase {
                self.step = .phrase(phrase)
            } else {
                self.step = .waiting
                await self.check()
            }
        }
    }

    /// The person says they kept their phrase.
    func keptPhrase() async {
        step = .waiting
        await check()
    }

    /// Asks whether someone let the person in, or said no.
    func check() async {
        guard step == .waiting, let space else { return }
        await sync.refreshCarried()
        guard let found = sync.status.carriers.lazy.compactMap({ self.sync.carried[$0.id]?.first { $0.id == space } }).first else { return }
        if found.refused == true {
            step = .refused
        } else if found.canBring {
            step = .ready(found)
        } else if let place = found.space {
            step = .brought(URL(filePath: place, directoryHint: .isDirectory))
        }
    }

    func watch(every pause: Duration = .seconds(3)) async {
        while !Task.isCancelled {
            await check()
            try? await Task.sleep(for: pause)
        }
    }

    func bring() async {
        guard case .ready(let space) = step else { return }
        isBusy = true
        defer { isBusy = false }
        if let url = await sync.bring(space) { step = .brought(url) } else { errorMessage = sync.errorMessage }
    }

    private func perform(_ work: @escaping () async throws -> Void) async {
        isBusy = true
        errorMessage = nil
        defer { isBusy = false }
        do { try await work() } catch { errorMessage = SyncText.error(error) }
    }
}
