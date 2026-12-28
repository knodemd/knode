import Foundation

/// How a space stands with the person's other devices and with other people.
enum SyncStatus: Hashable, Sendable {
    /// Nothing leaves this device.
    case localOnly
    /// It is on, and its first round has not run.
    case waiting
    case syncing
    case upToDate(since: Date)
    /// Something of another device has not arrived, or could not be used.
    case incomplete
    /// No connection. `waiting`: something written here has not been sent.
    case offline(waiting: Bool)
    /// Something only the person can put right.
    case needsAttention(SyncProblem)
    /// It does not sync any more: an owner deleted it on the server, or the person was taken out.
    case over(deleted: Bool)

    var needsPerson: Bool {
        switch self {
        case .needsAttention, .over: true
        default: false
        }
    }
}

/// Why sync could not do something, with the stable code of the core and words for a person.
struct SyncProblem: Error, LocalizedError, Hashable, Sendable {
    var code: String
    /// What the core says, in plain English: shown for a code the app does not know.
    var message: String

    init(_ code: String, _ message: String = "") {
        self.code = code
        self.message = message
    }

    init(_ error: any Error) {
        self = switch error {
        case let problem as SyncProblem: problem
        case StoreError.sync(let code, let message): SyncProblem(code, message)
        case StoreError.readOnly: SyncProblem("read_only")
        default: SyncProblem("other", error.localizedDescription)
        }
    }

    /// Trying again later is enough.
    var isOffline: Bool { code == "offline" }
    /// Nothing is wrong here: what is on the other side does not answer.
    var isAway: Bool { isOffline || code == "devices_unreachable" }
    /// The space does not sync any more, and never will by trying.
    var isOver: Bool { code == "gone" || code == "space_deleted" }
    /// Deleting was refused because something would be lost, and the person may go on anyway.
    var losesSomething: Bool { code == "files_missing" || code == "spaces_missing" }
    /// It is about the whole server or account, not about one space.
    var isOfCarrier: Bool { ["signed_out", "unknown_account", "wrong_host", "redirected", "bad_address"].contains(code) }

    /// A computer of the person that does not answer: what to look at, when its address says that
    /// it is one, and not a server somewhere.
    static func macAway(_ carrier: SyncCarrierInfo) -> SyncProblem? {
        guard let host = carrier.address.flatMap(URL.init(string:))?.host()?.lowercased() else { return nil }
        let isNear = host.hasSuffix(".ts.net") || host.hasSuffix(".local") || host == "localhost" || host.wholeMatch(of: /[0-9.]+|\[?[0-9a-f:]+\]?/) != nil
        return isNear ? macAway(host) : nil
    }

    static func macAway(_ host: String) -> SyncProblem { SyncProblem("devices_unreachable", host) }

    /// The same while something is being set up, when nothing written waits for it.
    var whileSettingUp: SyncProblem { isOffline ? SyncProblem("unreachable") : self }

    var errorDescription: String? {
        switch code {
        case "unreachable": String(localized: "The server doesn't answer. Check its address and your connection, and try again.")
        case "offline": String(localized: "There is no connection. What you write is kept here and sent later.")
        case "signed_out": String(localized: "This device was taken off your devices. Connect it again with a code from your Mac, or stop using the server here and set it up again with your recovery phrase.")
        case "unknown_account": String(localized: "The server doesn't know this recovery phrase. Check the address and the phrase.")
        case "invite_required": String(localized: "This server asks for a code. Whoever runs it can give you one.")
        case "no_invitation": String(localized: "The code or the invitation was used, was cancelled or has ended. Ask for another.")
        case "space_deleted": String(localized: "An owner deleted this space on the server, for everyone. Your copy stays on this device.")
        case "gone": String(localized: "You are not in this space any more. Your copy stays on this device.")
        case "other_phrase": String(localized: "Your devices already use another recovery phrase, and one phrase opens everything. To use that one here, stop syncing and forget the phrase of this device first.")
        case "carrier_exists": String(localized: "This device already uses that server.")
        case "other_carrier": String(localized: "This space already syncs in another way, and a space has only one.")
        case "owns_shared": String(localized: "You own spaces with other people. Pass each one on, or delete it from the server, and try again.") + (message.isEmpty ? "" : "\n\n" + sentence)
        case "files_missing": String(localized: "Some attached files are not on this device and could not be brought. Nothing was deleted. Try again when the device that has them is on.")
        case "spaces_missing": String(localized: "Some of your spaces on this server are not on this device. Nothing was deleted. Bring them here first, from Settings > Devices.")
        case "wrong_name": String(localized: "That is not the name of the space. Nothing was deleted.")
        case "not_let_in": String(localized: "Nobody has let you in yet. It happens by itself when a device of an owner or an admin is on.")
        case "log": String(localized: "The server shows another history of this space. Sync has stopped to keep your notes safe. Ask whoever runs the server.")
        case "update_needed": String(localized: "A device with a newer Knode changed who is in this space. Update Knode here to go on syncing. Your notes are safe.")
        case "key": String(localized: "These are not the words of a recovery phrase. Check each one and their order.")
        case "wrong_host", "redirected": String(localized: "The server goes by another address. Ask whoever runs it for the right one.")
        case "bad_address": String(localized: "This is not the address of a server. It looks like https://notes.example.com.")
        case "disk_full", "limit_reached": String(localized: "There is no room left on the server. Tell whoever runs it.")
        case "last_owner": String(localized: "A space always has an owner. Make someone else its owner before you leave.")
        case "owners_only": String(localized: "Only an owner can do this.")
        case "not_allowed": String(localized: "Your role in this space doesn't allow this.")
        case "no_teams": String(localized: "People share a space through a Knode server, and this one doesn't go through one.")
        case "bad_link": String(localized: "This is not the whole link of an invitation. Copy all of it and paste it again.")
        case "wrong_space", "other_server": String(localized: "The link and the server don't agree. Don't accept it, and ask for another.")
        case "already_member": String(localized: "You are in this space already.")
        case "not_member", "not_waiting": String(localized: "This person is not there any more.")
        case "already_owner": String(localized: "You own this space already.")
        case "too_large": String(localized: "This is too long to send.")
        case "note_too_long": String(localized: "A note is too long for a link. Split it, or share a project without it.")
        case "link_server_gone": String(localized: "This link is on a server that this device does not use any more, so it can't be ended from here. Add the server again with your recovery phrase.")
        case "contents_changed": String(localized: "What the link would show has changed. Look at it again before you make it.")
        case "nothing_to_share": String(localized: "There is no note to show.")
        case "devices_not_a_link": String(localized: "This is not a code to connect a device. On your Mac, open Settings > Devices > Connect a device.")
        case "devices_newer": String(localized: "This code is from a newer Knode. Update Knode on this device and try again.")
        case "devices_other_account": String(localized: "This device already uses Knode as someone else, so nothing changed. To connect it to this Mac, first stop its sync and forget its recovery phrase, in Settings > Devices > Advanced.")
        case "devices_expired": String(localized: "The code has ended. Make a new one on your Mac.")
        case "devices_refused": String(localized: "Your Mac didn't let this device in. To try again, make a new code there.")
        case "devices_contested": String(localized: "Another device used the same code, so neither came in. Make a new code and let nobody else see it.")
        case "devices_old_server": String(localized: "Knode on your Mac needs an update to connect devices with a code.")
        case "devices_no_space": String(localized: "Your Mac has not sent it yet. Open Knode there and try again.")
        case "devices_unreachable":
            String(localized: "Your Mac is asleep or this device is not in its network.") + (message.hasSuffix(".ts.net") ? " " + String(localized: "Check that Tailscale is on.") : "")
        case let code where code.hasPrefix("devices_"): String(localized: "It couldn't connect. Make a new code on your Mac and try again.")
        case "read_only": String(localized: "You can only read this space.")
        case "no_icloud": String(localized: "This version of Knode has no iCloud.")
        case "no_account": String(localized: "Nobody is signed in to iCloud on this device. Sign in in the Settings app.")
        case "icloud_full": String(localized: "Your iCloud storage is full, so some notes wait here.")
        default: message.isEmpty ? String(localized: "Sync couldn't do this. Try again later.") : CoreText.error(kind: "sync_\(code)", message: sentence)
        }
    }

    private var sentence: String { message.hasSuffix(".") ? String(message.dropLast()) : message }
}

/// What someone may do in a space.
enum Role: String, CaseIterable, Codable, Sendable {
    case owner, admin, editor, reader

    var title: String {
        switch self {
        case .owner: String(localized: "Owner")
        case .admin: String(localized: "Admin")
        case .editor: String(localized: "Can edit")
        case .reader: String(localized: "Can read")
        }
    }

    var explanation: String {
        switch self {
        case .owner: String(localized: "Does everything, also delete the space for everyone.")
        case .admin: String(localized: "Edits, and decides who comes in as an editor or a reader.")
        case .editor: String(localized: "Reads, writes and deletes notes.")
        case .reader: String(localized: "Reads everything and changes nothing.")
        }
    }

    var runsPeople: Bool { self == .owner || self == .admin }
    /// The roles this one may give.
    var gives: [Role] {
        switch self {
        case .owner: [.reader, .editor, .admin]
        case .admin: [.reader, .editor]
        default: []
        }
    }
    /// Whether this one may change or take out someone with `other`.
    func manages(_ other: Role) -> Bool { self == .owner ? other != .owner : self == .admin && (other == .editor || other == .reader) }
}
