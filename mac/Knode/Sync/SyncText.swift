import Foundation

/// How a space that syncs is doing, for its sign in the list and its line in the settings.
struct SyncSign: Hashable, Sendable {
    enum Kind: Hashable, Sendable {
        case upToDate, syncing, offline, needsYou, over
    }

    var kind: Kind
    /// A few words, such as "Up to date".
    var title: String
    /// What happens to the notes, and what to do, in a sentence or two.
    var detail: String
}

enum SyncText {
    /// What went wrong, in the app's words: those of the core for a kind the app does not know.
    static func error(_ error: any Error) -> String {
        switch error {
        case let error as ServiceError: error.localizedDescription
        case let error as SyncFailure: error.localizedDescription
        default: error.localizedDescription
        }
    }

    static func error(kind: String?, message: String?) -> String {
        CoreText.error(kind: kind, message: message ?? String(localized: "Something went wrong"))
    }

    static func date(_ seconds: Int64) -> String {
        Date(timeIntervalSince1970: TimeInterval(seconds)).formatted(date: .abbreviated, time: .omitted)
    }

    static func ago(milliseconds: Int64) -> String {
        Date(unixMilliseconds: milliseconds).formatted(.relative(presentation: .named))
    }

    /// The sign of a space. `cloud` is the iCloud it goes through, when it does.
    @MainActor
    static func sign(of space: SyncedSpace, carrier: SyncCarrier?, cloud: CloudSync?) -> SyncSign {
        if space.isGone {
            return SyncSign(kind: .over, title: String(localized: "Sync ended"),
                            detail: error(kind: space.errorKind ?? "sync_gone", message: space.error))
        }
        if let problem = carrier?.error {
            return SyncSign(kind: .needsYou, title: String(localized: "Needs you"), detail: error(kind: carrier?.errorKind, message: problem))
        }
        if let problem = cloud?.problem {
            return SyncSign(kind: .needsYou, title: String(localized: "Needs you"), detail: problem)
        }
        switch space.state {
        case "failed":
            return SyncSign(kind: .needsYou, title: String(localized: "Needs you"), detail: error(kind: space.errorKind, message: space.error))
        case "offline":
            return offline(waiting: space.toSend ?? 0)
        case "syncing", "waiting":
            return SyncSign(kind: .syncing, title: String(localized: "Syncing"), detail: String(localized: "Changes are on their way. You can go on working."))
        default: break
        }
        if let keys = space.keysMissing, let key = keys.first {
            return SyncSign(kind: .needsYou, title: String(localized: "Needs you"), detail: missingKey(key))
        }
        if space.refused?.isEmpty == false {
            return SyncSign(kind: .needsYou, title: String(localized: "Some changes were left out"),
                            detail: String(localized: "Some changes could not be sent or were not accepted. Everything else is up to date, and Knode tries them again."))
        }
        if let waiting = cloud?.waitingOffline {
            return offline(waiting: waiting)
        }
        if cloud?.isMoving == true {
            return SyncSign(kind: .syncing, title: String(localized: "Syncing"), detail: String(localized: "Changes are on their way. You can go on working."))
        }
        if (space.missing ?? 0) + (space.waiting ?? 0) + (space.lost ?? 0) > 0 {
            return SyncSign(kind: .syncing, title: String(localized: "More to come"),
                            detail: String(localized: "Another device has changes that have not arrived yet. They come when it is on and connected."))
        }
        let when = space.syncedAt.map { String(localized: "Synced \(ago(milliseconds: $0)).") }
        return SyncSign(kind: .upToDate, title: String(localized: "Up to date"), detail: when ?? String(localized: "Everything is on your other devices."))
    }

    private static func offline(waiting: Int) -> SyncSign {
        SyncSign(kind: .offline, title: String(localized: "Offline"),
                 detail: waiting > 0
                     ? String(localized: "\(waiting) changes wait on this Mac and go as soon as there is a connection.")
                     : String(localized: "Your notes are on this Mac. Changes go as soon as there is a connection."))
    }

    static func missingKey(_ key: SyncedSpace.MissingKey) -> String {
        guard let name = key.name, !name.isEmpty else {
            return String(localized: "Some notes cannot be opened on this Mac: a key is missing. What is locked with it waits.")
        }
        return String(localized: "Some notes cannot be opened on this Mac: a key made by \(name) is missing. What is locked with it waits. Ask \(name) to open Knode, or whoever runs the server.")
    }

    /// Notes erased for good on another device that the person had written in here.
    static func erasedElsewhere(_ notes: [SyncedSpace.KeptNote]) -> String {
        let titles = notes.map { String(localized: "“\($0.title)”") }.formatted(.list(type: .and))
        return String(localized: "Someone erased notes you had changed: \(titles). What you had is in Recently Deleted for 30 days, only on this Mac.",
                      comment: "The value is the title of a note, or several: “Plan” and “Trip”")
    }

    /// The other things worth knowing about a space, one sentence each.
    static func notices(of space: SyncedSpace) -> [String] {
        var notices: [String] = []
        if let kept = space.keptHere, kept > 0 {
            notices.append(String(localized: "\(kept) changes stayed on this Mac: you made them and can only read this space now."))
        }
        if let files = space.missingFiles, files > 0 {
            notices.append(String(localized: "\(files) attached files are not on this Mac yet. Each one comes when you open its note."))
        }
        if let left = space.leftOut, left > 0 {
            notices.append(String(localized: "\(left) things stay on this Mac, because another app wrote them in a way Knode cannot send."))
        }
        if space.snapshotRefused != nil {
            notices.append(String(localized: "There is little room left where this space is kept. Everything still arrives, but a new device takes longer to start."))
        }
        return notices
    }
}

extension SyncRole {
    var title: String {
        switch self {
        case .owner: String(localized: "role.owner", defaultValue: "Owner", comment: "What a person is in a shared space")
        case .admin: String(localized: "role.admin", defaultValue: "Admin", comment: "What a person is in a shared space")
        case .editor: String(localized: "role.editor", defaultValue: "Editor", comment: "What a person is in a shared space")
        case .reader: String(localized: "role.reader", defaultValue: "Reader", comment: "What a person is in a shared space")
        }
    }

    /// What it lets a person do.
    var detail: String {
        switch self {
        case .owner: String(localized: "Does everything, and can delete the space.")
        case .admin: String(localized: "Writes, and lets in or takes out editors and readers.")
        case .editor: String(localized: "Reads and writes notes.")
        case .reader: String(localized: "Reads notes and changes nothing.")
        }
    }

    var managesPeople: Bool { self == .owner || self == .admin }
    /// The roles a person with this one may give to others.
    var gives: [SyncRole] {
        switch self {
        case .owner: [.reader, .editor, .admin]
        case .admin: [.reader, .editor]
        case .editor, .reader: []
        }
    }

    /// Whether a person with this role may change or take out one with `other`.
    func manages(_ other: SyncRole) -> Bool { gives.contains(other) }
}

/// What stops the app before it asks the service.
enum SyncFailure: Error, Equatable, LocalizedError {
    /// The iCloud Keychain has another phrase than this Mac.
    case anotherPhrase
    /// iCloud cannot be reached, and the first time it has to.
    case cloudNeedsConnection
    case cloud(String)
    /// The phrase typed opens none of the spaces in iCloud.
    case phraseOpensNothing
    case notAPhrase
    /// Nothing is there yet to wait for, unlike a place already in use that stops answering.
    case placeUnreachable

    var errorDescription: String? {
        switch self {
        case .anotherPhrase: String(localized: "Your other Apple devices use another recovery phrase, and one person has only one. To use theirs here, stop syncing on this Mac first. Your notes stay.")
        case .cloudNeedsConnection: String(localized: "Knode cannot reach iCloud. Connect to the internet to turn it on for the first time.")
        case .cloud(let message): message
        case .phraseOpensNothing: String(localized: "That recovery phrase opens none of the spaces in your iCloud. Check that it is the one of your other device.")
        case .placeUnreachable: String(localized: "Nothing answers there. Check the address and your connection.")
        case .notAPhrase: String(localized: "A recovery phrase has 24 words. Paste all of them, in order.")
        }
    }
}

/// The 24 words, as people write them.
enum RecoveryPhrase {
    static func words(_ text: String) -> [String] {
        text.lowercased().split { !$0.isLetter }.map(String.init)
    }

    static func read(_ text: String) throws -> String {
        let words = words(text)
        guard words.count == 24 else { throw SyncFailure.notAPhrase }
        return words.joined(separator: " ")
    }
}
