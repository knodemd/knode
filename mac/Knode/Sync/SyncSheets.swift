import SwiftUI

/// The sheets of sync and of the people of a space.
struct SyncSheetView: View {
    let request: SyncSheetRequest
    let close: () -> Void

    var body: some View {
        let sync = request.sync
        Group {
            switch request.sheet {
            case .cloud(let space): TurnOnCloudSheet(sync: sync, space: space, close: close)
            case .server(let space, let hasPhrase): ServerSheet(sync: sync, space: space, hasPhrase: hasPhrase, close: close)
            case .folder(let folder, let hasPhrase): FolderSheet(sync: sync, folder: folder, hasPhrase: hasPhrase, close: close)
            case .phrase: ShowPhraseSheet(sync: sync, close: close)
            case .stopAll: StopAllSheet(sync: sync, close: close)
            case .invite(let team): InviteSheet(team: team, close: close)
            case .open(let invite): OpenInviteSheet(invite: invite, close: close)
            case .compare(let team, let person, let purpose): CompareSheet(team: team, person: person, purpose: purpose, close: close)
            case .deleteSpace(let space, let name): DeleteSpaceSheet(sync: sync, space: space, name: name, close: close)
            case .share(let note, let title, let space): ShareNoteSheet(sync: sync, note: note, title: title, space: space, close: close)
            case .shareSpace(let space, let name, let projects): ShareSpaceSheet(sync: sync, space: space, name: name, projects: projects, close: close)
            case .connectDevice(let connect): ConnectDeviceSheet(connect: connect, close: close)
            case .joinDevice(let join): JoinDeviceSheet(join: join, close: close)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// The buttons under a sheet, with a spinner while something is asked.
struct SyncSheetActions<Leading: View, Trailing: View>: View {
    var isBusy = false
    @ViewBuilder var leading: Leading
    @ViewBuilder var trailing: Trailing

    init(isBusy: Bool = false, @ViewBuilder leading: () -> Leading = { EmptyView() }, @ViewBuilder trailing: () -> Trailing) {
        self.isBusy = isBusy
        self.leading = leading()
        self.trailing = trailing()
    }

    var body: some View {
        HStack(spacing: KSpace.x2) {
            leading
            Spacer(minLength: KSpace.x2)
            if isBusy { KSpinner().accessibilityLabel(String(localized: "Working")) }
            trailing
        }
    }
}

/// One sentence of what happens, with an icon.
struct SyncPoint: View {
    let glyph: KGlyph
    let text: String
    @Environment(\.kTheme) private var theme

    init(_ glyph: KGlyph, _ text: String) {
        self.glyph = glyph
        self.text = text
    }

    var body: some View {
        HStack(alignment: .top, spacing: KSpace.x3) {
            KIcon(glyph, size: .sm, color: theme.mark).padding(.top, 2).accessibilityHidden(true)
            Text(text).font(KFont.ui(13)).foregroundStyle(theme.fg).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
    }
}

/// Where 24 words are typed or pasted.
struct PhraseEditor: View {
    @Binding var text: String
    @Environment(\.kTheme) private var theme
    @FocusState private var focused: Bool

    var body: some View {
        KFieldBox(focused: focused, height: 88) {
            TextField("", text: $text, prompt: Text("Paste or type the 24 words").foregroundStyle(theme.muted), axis: .vertical)
                .textFieldStyle(.plain)
                .font(KFont.mono(13))
                .foregroundStyle(theme.fg)
                .lineLimit(4, reservesSpace: true)
                .padding(.vertical, KSpace.x2)
                .focused($focused)
                .accessibilityLabel(String(localized: "Recovery phrase"))
        }
        .onAppear { focused = true }
    }
}

/// The phrase made now, which has to be kept before going on.
struct KeepPhrase: View {
    let phrase: SyncModel.NewPhrase
    let done: () -> Void
    @State private var kept = false

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: String(localized: "Keep your recovery phrase"),
                         message: String(localized: "These 24 words open your notes on another device. Whoever has them can read your notes, and nobody can give them back to you, not even Knode."))
            if phrase.keychainFailed {
                KWarningText(String(localized: "Knode could not leave them in your iCloud Keychain, so you need to keep them yourself."))
            }
            PhraseGrid(phrase: phrase.phrase)
            KCheckbox(String(localized: "I have kept them in a safe place"), isOn: $kept)
            SyncSheetActions {
                CopyButton(text: phrase.phrase, isSecret: true, size: .regular)
            } trailing: {
                KButton(String(localized: "Continue"), kind: .primary, action: done).keyboardShortcut(.defaultAction).disabled(!kept)
            }
        }
    }
}

// MARK: iCloud

struct TurnOnCloudSheet: View {
    let sync: SyncModel
    let space: URL?
    let close: () -> Void
    @State var asksPhrase = false
    @State private var typed = ""

    var body: some View {
        if let phrase = sync.newPhrase {
            KeepPhrase(phrase: phrase) {
                sync.newPhrase = nil
                close()
            }
        } else if asksPhrase {
            VStack(alignment: .leading, spacing: KSpace.x5) {
                KSheetHeader(title: String(localized: "Your iCloud already has spaces"),
                             message: String(localized: "Another device of yours put them there. Type its recovery phrase to use them here too. On that device it is in Settings, under Devices."))
                PhraseEditor(text: $typed)
                if let error = sync.errorMessage { KErrorText(error) }
                SyncSheetActions(isBusy: sync.isBusy) {
                    KButton(String(localized: "I do not have it"), kind: .ghost) { turnOn(apart: true) }
                        .disabled(sync.isBusy)
                        .kTooltip(String(localized: "Starts anew: this Mac gets a phrase of its own and does not see those spaces"))
                } trailing: {
                    KButton(String(localized: "Cancel"), action: close)
                    KButton(String(localized: "Continue"), kind: .primary) { turnOn(phrase: typed) }
                        .keyboardShortcut(.defaultAction)
                        .disabled(sync.isBusy || typed.isEmpty)
                }
            }
        } else {
            VStack(alignment: .leading, spacing: KSpace.x5) {
                KSheetHeader(title: String(localized: "Your notes on your other devices"),
                             message: String(localized: "Knode keeps a copy of the space in your own iCloud, and your other devices follow it."))
                VStack(alignment: .leading, spacing: KSpace.x3) {
                    SyncPoint(.note, String(localized: "Everything in the space goes: notes, their history, links and attached files."))
                    SyncPoint(.private, String(localized: "It is locked on this Mac before it leaves. Apple cannot read it."))
                    SyncPoint(.key, String(localized: "What unlocks it, your recovery phrase, is kept in your iCloud Keychain. You can see it and copy it in Settings. Keep it somewhere else too, in case you lose all your devices."))
                    SyncPoint(.cloud, String(localized: "Knode sends and brings changes while it is open. With the app closed they wait, and go when you open it."))
                }
                if let error = sync.errorMessage { KErrorText(error) }
                SyncSheetActions(isBusy: sync.isBusy) {
                    KButton(String(localized: "Cancel"), action: close)
                    KButton(String(localized: "Turn on"), icon: .cloud, kind: .primary) { turnOn() }
                        .keyboardShortcut(.defaultAction)
                        .disabled(sync.isBusy)
                }
            }
        }
    }

    private func turnOn(phrase: String? = nil, apart: Bool = false) {
        Task {
            switch await sync.turnOnCloud(for: space, phrase: phrase, apart: apart) {
            case .done: if sync.newPhrase == nil { close() }
            case .needsPhrase: asksPhrase = true
            case .failed: break
            }
        }
    }
}

// MARK: A server or a folder

struct ServerSheet: View {
    let sync: SyncModel
    let space: URL?
    @State var hasPhrase: Bool
    let close: () -> Void
    @State private var address = ""
    @State private var name = ""
    @State private var code = ""
    @State private var phrase = ""

    var body: some View {
        if let new = sync.newPhrase {
            KeepPhrase(phrase: new) {
                sync.newPhrase = nil
                finish()
            }
        } else {
            VStack(alignment: .leading, spacing: KSpace.x5) {
                KSheetHeader(title: String(localized: "Use a Knode server"), message: message)
                SyncField(String(localized: "Address of the server")) {
                    KTextField("https://knode.example.com", text: $address, icon: .web) { connect() }
                }
                if hasPhrase {
                    SyncField(String(localized: "Recovery phrase")) { PhraseEditor(text: $phrase) }
                } else {
                    SyncField(String(localized: "Your name"), detail: String(localized: "The people you share a space with see it.")) {
                        KTextField("Ada", text: $name) { connect() }
                    }
                    SyncField(String(localized: "Code, if they gave you one")) {
                        KTextField(String(localized: "Optional"), text: $code, mono: true) { connect() }
                    }
                }
                if let error = sync.errorMessage { KErrorText(error) }
                SyncSheetActions(isBusy: sync.isBusy) {
                    if !sync.isSetUp {
                        KButton(hasPhrase ? String(localized: "I am new here") : String(localized: "I have a phrase"), kind: .ghost) { hasPhrase.toggle() }
                            .disabled(sync.isBusy)
                    }
                } trailing: {
                    KButton(String(localized: "Cancel"), action: close)
                    KButton(String(localized: "Connect"), kind: .primary) { connect() }
                        .keyboardShortcut(.defaultAction)
                        .disabled(!canConnect)
                }
            }
        }
    }

    private var message: String {
        space == nil
            ? String(localized: "A server that you or someone you trust runs. It keeps your spaces locked: it cannot read your notes.")
            : String(localized: "People share a space through a Knode server, which you or someone you trust runs. It keeps the space locked and cannot read your notes.")
    }

    private var canConnect: Bool {
        guard !sync.isBusy, SyncModel.trimmed(address) != nil else { return false }
        return hasPhrase ? !phrase.isEmpty : SyncModel.trimmed(name) != nil
    }

    private func connect() {
        guard canConnect, let typed = SyncModel.trimmed(address) else { return }
        let address = typed.contains("://") ? typed : "https://\(typed)"
        Task {
            if await sync.use(.server(address), name: name, invite: code, phrase: hasPhrase ? phrase : nil), sync.newPhrase == nil { finish() }
        }
    }

    /// Puts the space that was to be shared on the server.
    private func finish() {
        guard let space, let server = sync.servers.last else { return close() }
        Task { if await sync.add(space, to: server.id) { close() } }
    }
}

struct FolderSheet: View {
    let sync: SyncModel
    let folder: URL
    @State var hasPhrase: Bool
    let close: () -> Void
    @State private var phrase = ""

    var body: some View {
        if let new = sync.newPhrase {
            KeepPhrase(phrase: new) {
                sync.newPhrase = nil
                close()
            }
        } else {
            VStack(alignment: .leading, spacing: KSpace.x5) {
                KSheetHeader(title: String(localized: "Sync through a folder"),
                             message: String(localized: "For a disk or a folder that your devices share, such as one on your network. What Knode writes there is locked: whoever opens the folder sees sizes and dates, not your notes."))
                KSettingRow(String(localized: "Folder"), detail: folder.path(percentEncoded: false).replacing(NSHomeDirectory(), with: "~")) { EmptyView() }
                if hasPhrase { SyncField(String(localized: "Recovery phrase")) { PhraseEditor(text: $phrase) } }
                if let error = sync.errorMessage { KErrorText(error) }
                SyncSheetActions(isBusy: sync.isBusy) {
                    if !sync.isSetUp {
                        KButton(hasPhrase ? String(localized: "I am new here") : String(localized: "I have a phrase"), kind: .ghost) { hasPhrase.toggle() }
                            .disabled(sync.isBusy)
                    }
                } trailing: {
                    KButton(String(localized: "Cancel"), action: close)
                    KButton(String(localized: "Use this folder"), kind: .primary) {
                        Task { if await sync.use(.folder(folder), phrase: hasPhrase ? phrase : nil), sync.newPhrase == nil { close() } }
                    }
                    .keyboardShortcut(.defaultAction)
                    .disabled(sync.isBusy || (hasPhrase && phrase.isEmpty))
                }
            }
        }
    }
}

// MARK: The phrase

struct ShowPhraseSheet: View {
    let sync: SyncModel
    let close: () -> Void
    @State private var phrase: String?

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetTitle(title: String(localized: "Your recovery phrase"),
                        message: String(localized: "These 24 words open your notes on another device. Whoever has them can read your notes. Keep them somewhere safe, in case you lose all your devices."), close: close)
            if let phrase {
                PhraseGrid(phrase: phrase)
            } else if let error = sync.errorMessage {
                KErrorText(error)
            } else {
                HStack { Spacer(); KSpinner(); Spacer() }.frame(minHeight: 120)
            }
            SyncSheetActions {
                if let phrase { CopyButton(text: phrase, isSecret: true, size: .regular) }
            } trailing: {
                KButton(String(localized: "Done"), kind: .primary) {
                    sync.newPhrase = nil
                    close()
                }
                .keyboardShortcut(.defaultAction)
            }
        }
        .task { phrase = await sync.phrase() }
    }
}

/// Stopping everything forgets the phrase on this Mac, and nothing else does, so it is shown first.
struct StopAllSheet: View {
    let sync: SyncModel
    let close: () -> Void
    @State private var phrase: String?
    @State private var kept = false
    @State private var endsLinks = false

    var body: some View {
        if sync.serverGoesOn { goesOn } else { ask }
    }

    /// Everything stopped but the server the person runs themselves.
    private var goesOn: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: String(localized: "This Mac no longer syncs"),
                         message: String(localized: "The Knode Cloud on this Mac goes on, because you set it up yourself. To stop it too, do it where you started it."))
            SyncSheetActions { KButton(String(localized: "Done"), kind: .primary, action: close).keyboardShortcut(.defaultAction) }
        }
    }

    private var ask: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: sync.isSetUp ? String(localized: "Stop syncing on this Mac?") : String(localized: "Forget your recovery phrase?"),
                         message: sync.isSetUp ? String(localized: "Your notes stay on this Mac and on your other devices, and stop following each other. This Mac also forgets your recovery phrase: to connect your devices here again you will have to type it.")
                            : String(localized: "Without it, nobody can open what you left on a server or in a folder. Your notes stay on this Mac."))
            if let phrase { PhraseGrid(phrase: phrase) }
            KCheckbox(String(localized: "I have kept them in a safe place"), isOn: $kept)
            if sync.hosting?.isHost == true {
                KWarningText(String(localized: "Your devices meet on this Mac, and that stops too: they no longer follow each other until you connect them again."))
            }
            if sync.linksWorking > 0 {
                KExplanation(LinksThatStay.warning(sync.linksWorking))
                KCheckbox(String(localized: "End the links first"), isOn: $endsLinks)
            }
            if let error = sync.errorMessage { KErrorText(error) }
            SyncSheetActions(isBusy: sync.isBusy) {
                if let phrase { CopyButton(text: phrase, isSecret: true, size: .regular) }
            } trailing: {
                KButton(String(localized: "Cancel"), action: close)
                KButton(sync.isSetUp ? String(localized: "Stop syncing") : String(localized: "Forget it"), kind: .destructive) {
                    Task { if await sync.stopEverything(endingLinks: endsLinks), !sync.serverGoesOn { close() } }
                }
                .disabled(!kept || sync.isBusy)
            }
        }
        .task { phrase = await sync.phrase() }
        .task { await sync.hosting?.checkHost() }
    }
}

// MARK: People

struct InviteSheet: View {
    let team: TeamModel
    let close: () -> Void
    @State private var role = SyncRole.editor
    @State private var days = 7
    @State var made: NewInvite?

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            if let made {
                KSheetHeader(title: String(localized: "Send this link"),
                             message: String(localized: "It lets in one person, once. It is not shown again: if you lose it, make another."))
                Text(made.link)
                    .font(KFont.mono(12))
                    .lineLimit(3)
                    .truncationMode(.middle)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(KSpace.x3)
                    .overlay(RoundedRectangle(cornerRadius: KRadius.control, style: .continuous).strokeBorder(.separator))
                KExplanation(String(localized: "Send it by a private message. Whoever opens it first goes in, until \(SyncText.date(made.invite.expiresAt)). They can go in while Knode is open on a device of yours."))
                if made.capture == "stopped" {
                    KWarningText(String(localized: "Your conversations with agents were being kept in this space. That has stopped, because other people will read it. You can turn it on again in Folders and capture."))
                }
                if let sources = made.pausedSources, !sources.isEmpty {
                    KWarningText(String(localized: "The sources that wrote in this space are paused, because other people will read it. You can start them again in Sources."))
                }
                SyncSheetActions {
                    KButton(String(localized: "Done"), action: close)
                    if let url = URL(string: made.link) {
                        ShareLink(item: url) {
                            HStack(spacing: KSpace.x2) { KIcon(.export, size: .sm); Text("Share") }
                        }
                        .buttonStyle(KButtonStyle())
                    }
                    CopyButton(text: made.link, isSecret: true, kind: .primary, size: .regular)
                }
            } else {
                KSheetHeader(title: String(localized: "Invite someone"),
                             message: String(localized: "They will see everything in the space, also what was written before. With other software they could also recover notes erased for good."))
                SyncField(String(localized: "What they may do"), detail: role.detail) {
                    KSegmented(selection: $role, options: team.mine.gives.map { KOption($0, $0.title) })
                }
                SyncField(String(localized: "The link works for")) {
                    KSegmented(selection: $days, options: [1, 7, 30].map { KOption($0, String(localized: "\($0) days")) })
                }
                LinksOfOthersNote()
                if let error = team.errorMessage { KErrorText(error) }
                SyncSheetActions(isBusy: team.isBusy) {
                    KButton(String(localized: "Cancel"), action: close)
                    KButton(String(localized: "Make the link"), icon: .link, kind: .primary) {
                        Task { made = await team.invite(role: role, days: days) }
                    }
                    .keyboardShortcut(.defaultAction)
                    .disabled(team.isBusy)
                }
            }
        }
    }
}

/// Before someone is let in, becomes an admin or gets the space: their code is compared.
struct CompareSheet: View {
    let team: TeamModel
    let person: TeamPerson
    let purpose: SyncSheet.Purpose
    let close: () -> Void
    @State private var role: SyncRole?
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: title, message: String(localized: "Ask them for the code they see in Knode, in Settings, under Sharing. Is it the same?"))
            VStack(spacing: KSpace.x2) {
                if !person.name.isEmpty { Text(person.name).font(KFont.ui(15, .semibold)).foregroundStyle(theme.fg) }
                CompareCode(code: person.code)
                if let before = person.knownAs { KChip(String(localized: "Was called \(before) before"), icon: .warning) }
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, KSpace.x3)
            switch purpose {
            case .letIn:
                KWarningText(String(localized: "Knode could not check that they had your link. Let them in only if you know who they are."))
                SyncField(String(localized: "What they may do"), detail: role?.detail ?? hint) {
                    KSegmented(selection: Binding(get: { role }, set: { role = $0 }), options: team.mine.gives.map { KOption(Optional($0), $0.title) })
                }
                LinksOfOthersNote()
            case .admin:
                KExplanation(String(localized: "They will write, and let in or take out editors and readers."))
            case .passOn:
                KExplanation(String(localized: "The space will be theirs: they can take you out of it or delete it. You stay as an admin. They are not asked first."))
            }
            if let error = team.errorMessage { KErrorText(error) }
            SyncSheetActions(isBusy: team.isBusy) {
                KButton(String(localized: "Cancel"), action: close)
                KButton(confirmTitle, kind: .primary, action: confirm)
                    .disabled(team.isBusy || (purpose == .letIn && role == nil))
            }
        }
    }

    private var title: String {
        switch purpose {
        case .letIn: String(localized: "Let \(person.title) in?")
        case .admin: String(localized: "Make \(person.title) an admin?")
        case .passOn: String(localized: "Pass the space on to \(person.title)?")
        }
    }

    private var confirmTitle: String {
        switch purpose {
        case .letIn: String(localized: "It is the same, let in")
        case .admin: String(localized: "It is the same, make admin")
        case .passOn: String(localized: "It is the same, pass it on")
        }
    }

    /// The role the server says they were invited as: said, never chosen for the person.
    private var hint: String? {
        person.person.map { String(localized: "They say they were invited as: \($0.title). You choose.") }
    }

    private func confirm() {
        Task {
            let done = switch purpose {
            case .letIn: if let role { await team.letIn(person, as: role) } else { false }
            case .admin: await team.setRole(.admin, of: person)
            case .passOn: await team.passOn(to: person)
            }
            if done { close() }
        }
    }
}

struct DeleteSpaceSheet: View {
    let sync: SyncModel
    let space: URL
    let name: String
    let close: () -> Void
    @State private var typed = ""

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: String(localized: "Delete \(name) from the server?"),
                         message: String(localized: "It is deleted there for everyone and for good, and cannot be put there again. Each person keeps the copy they have on their devices, without the files they never opened, and the copies stop following each other."))
            SyncField(String(localized: "Type the name of the space to go on")) { KTextField(name, text: $typed) }
            if let error = sync.errorMessage { KErrorText(error) }
            SyncSheetActions(isBusy: sync.isBusy) {
                KButton(String(localized: "Cancel"), action: close)
                // The error above says what would be lost.
                let anyway = sync.wouldLose
                KButton(anyway ? String(localized: "Delete it and lose that") : String(localized: "Delete for everyone"), icon: .delete, kind: .destructive) {
                    Task { if await sync.deleteSpace(space, typed: typed, anyway: anyway) { close() } }
                }
                .disabled(sync.isBusy || SyncModel.trimmed(typed) == nil)
            }
        }
    }
}

// MARK: Opening an invitation

struct OpenInviteSheet: View {
    @Bindable var invite: OpenInviteModel
    let close: () -> Void
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            switch invite.step {
            case .paste: paste
            case .newServer(let server): newServer(server)
            case .invited(let who, let server): invited(who, server: server)
            case .phrase(let phrase): KeepPhrase(phrase: .init(phrase: phrase)) { Task { await invite.keptPhrase() } }
            case .waiting: waiting
            case .refused:
                KSheetHeader(title: String(localized: "You were not let in"),
                             message: String(localized: "Someone who runs the space said no. Nothing of yours was sent. If it was a mistake, ask them for another link."))
                SyncSheetActions { KButton(String(localized: "Done"), kind: .primary, action: close).keyboardShortcut(.defaultAction) }
            case .ready(let space): ready(space)
            case .brought: brought
            }
        }
        .task {
            if invite.step == .paste, !invite.link.isEmpty { await invite.look() }
            await invite.watch()
        }
    }

    @ViewBuilder private var error: some View {
        if let message = invite.errorMessage { KErrorText(message) }
    }

    private var paste: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: String(localized: "Open an invitation"),
                         message: String(localized: "Paste the link someone sent you to share a space with you."))
            KTextField("https://knode.example.com/i/…", text: $invite.link, icon: .link) { Task { await invite.look() } }
            error
            SyncSheetActions(isBusy: invite.isBusy) {
                KButton(String(localized: "Cancel"), action: close)
                KButton(String(localized: "Continue"), kind: .primary) { Task { await invite.look() } }
                    .keyboardShortcut(.defaultAction)
                    .disabled(invite.isBusy || invite.link.isEmpty)
            }
        }
    }

    private func newServer(_ server: String) -> some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: String(localized: "Someone shares a space with you"),
                         message: String(localized: "It is on the server \(server), which this Mac does not use yet. Go on only if you know who sent you the link."))
            VStack(alignment: .leading, spacing: KSpace.x3) {
                SyncPoint(.private, String(localized: "Your own spaces stay as they are. Nothing of them goes to that server."))
                SyncPoint(.people, String(localized: "What you write in the shared space, everyone in it can read."))
            }
            SyncField(String(localized: "Your name"), detail: String(localized: "The people in the space see it.")) {
                KTextField("Ada", text: $invite.name) { Task { await invite.accept() } }
            }
            error
            SyncSheetActions(isBusy: invite.isBusy) {
                KButton(String(localized: "Cancel"), action: close)
                KButton(String(localized: "Accept"), kind: .primary) { Task { await invite.accept() } }
                    .keyboardShortcut(.defaultAction)
                    .disabled(invite.isBusy || SyncModel.trimmed(invite.name) == nil)
            }
        }
    }

    private func invited(_ invited: Invited, server: String) -> some View {
        let role = SyncRole(rawValue: invited.role)
        let who = invited.name.isEmpty ? String(localized: "Someone") : invited.name
        return VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: String(localized: "\(who) shares a space with you"),
                         message: String(localized: "It is on the server \(server). You will see its name once you are let in."))
            if let role {
                KSettingRow(String(localized: "You go in as: \(role.title)"), detail: role.detail) { EmptyView() }
            }
            SyncPoint(.people, String(localized: "What you write in the shared space, everyone in it can read."))
            error
            SyncSheetActions(isBusy: invite.isBusy) {
                KButton(String(localized: "Cancel"), action: close)
                KButton(String(localized: "Accept"), kind: .primary) { Task { await invite.accept() } }
                    .keyboardShortcut(.defaultAction)
                    .disabled(invite.isBusy)
            }
        }
    }

    private var waiting: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: String(localized: "Waiting to be let in"),
                         message: String(localized: "It happens by itself when a device of someone who runs the space is on. You can close this: the space will be in Settings, under Sharing."))
            if let code = invite.sync.status.code {
                VStack(spacing: KSpace.x2) {
                    Text("Your code").kLineStyle(10.5).foregroundStyle(theme.muted)
                    CompareCode(code: code)
                    Text("If they ask for it, tell them this code.").font(KFont.ui(12)).foregroundStyle(theme.muted)
                }
                .frame(maxWidth: .infinity)
            }
            error
            SyncSheetActions(isBusy: true) {
                KButton(String(localized: "Close"), action: close).keyboardShortcut(.defaultAction)
            }
        }
    }

    private func ready(_ space: CarriedSpace) -> some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: String(localized: "You are in"),
                         message: String(localized: "The space is called \(space.name). Bring it to this Mac to read it here."))
            if let role = space.role.flatMap(SyncRole.init) {
                KSettingRow(role.title, detail: role.detail) { EmptyView() }
            }
            error
            SyncSheetActions(isBusy: invite.isBusy) {
                KButton(String(localized: "Later"), action: close)
                KButton(String(localized: "Bring to this Mac"), icon: .import, kind: .primary) { Task { await invite.bring() } }
                    .keyboardShortcut(.defaultAction)
                    .disabled(invite.isBusy)
            }
        }
    }

    private var brought: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetHeader(title: String(localized: "The space is on this Mac"),
                         message: String(localized: "It is in the list of spaces. Its notes are arriving."))
            KExplanation(String(localized: "Your conversations with agents are not kept in it unless you turn that on, in Folders and capture. If you do, everyone in the space can read them."))
            SyncSheetActions { KButton(String(localized: "Done"), kind: .primary, action: close).keyboardShortcut(.defaultAction) }
        }
    }
}

// MARK: Read-only links

/// A link anyone can open to read one note.
struct ShareNoteSheet: View {
    let sync: SyncModel
    let note: Node.ID
    let title: String
    let space: URL
    let close: () -> Void
    @State private var days: Int? = 7
    @State private var carrier: String?
    @State var made: NewNoteLink?

    /// The links there are to this note.
    private var links: [SharedNote] { sync.sharedNotes.filter { $0.node == note } }
    private var places: [SyncCarrier] { sync.servers.filter { sync.sharesNotes.contains($0.id) } }

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x5) {
            KSheetTitle(title: String(localized: "A link to “\(title)”"),
                        message: String(localized: "Whoever has the link can read the title and the text of the note as they are now, without the attached files. Later changes do not show."), close: close)
            if let made {
                HStack(spacing: KSpace.x2) {
                    Text(made.link).font(KFont.mono(12)).lineLimit(1).truncationMode(.middle).textSelection(.enabled)
                    Spacer(minLength: KSpace.x2)
                    if let url = URL(string: made.link) {
                        ShareLink(item: url) { HStack(spacing: KSpace.x2) { KIcon(.export, size: .sm); Text("Share") } }
                            .buttonStyle(KButtonStyle(size: .small))
                    }
                    CopyButton(text: made.link, isSecret: true, kind: .primary)
                }
                KExplanation(String(localized: "It is not shown again. You can stop it here at any time, but whoever opened it may have kept the text."))
            } else {
                if places.count > 1 {
                    SyncField(String(localized: "Server")) {
                        KDropdown(selection: $carrier, options: places.map { KOption(Optional($0.id), sync.placeName(of: $0)) })
                    }
                }
                SyncField(String(localized: "The link works for")) {
                    KSegmented(selection: $days, options: [KOption(1, String(localized: "\(1) days")), KOption(7, String(localized: "\(7) days")),
                                                          KOption(30, String(localized: "\(30) days")), KOption(nil, String(localized: "Until I stop it"))])
                }
            }
            if !links.isEmpty {
                KSectionLabel(String(localized: "Links to this note"))
                ForEach(links) { link in SharedNoteRow(sync: sync, note: link, showsTitle: false) }
            }
            if let error = sync.errorMessage { KErrorText(error) }
            SyncSheetActions(isBusy: sync.isBusy) {
                KButton(made == nil ? String(localized: "Cancel") : String(localized: "Done"), action: close)
                if made == nil {
                    KButton(String(localized: "Make the link"), icon: .link, kind: .primary) {
                        guard let place = carrier ?? places.first?.id else { return }
                        Task { made = await sync.share(note, in: space, days: days, through: place) }
                    }
                    .keyboardShortcut(.defaultAction)
                    .disabled(sync.isBusy || places.isEmpty)
                }
            }
        }
        .task {
            await sync.loadSharedNotes()
            if carrier == nil { carrier = places.first { $0.id == sync.server(for: space)?.id }?.id ?? places.first?.id }
        }
    }
}

struct SharedNoteRow: View {
    let sync: SyncModel
    let note: SharedNote
    var showsTitle = true

    var body: some View {
        KSettingRow(showsTitle ? title : String(localized: "Made on \(SyncText.date(note.createdAt))"), detail: detail) {
            KButton(note.over == "ended" ? String(localized: "Remove") : String(localized: "Stop"), icon: note.over == "ended" ? .close : .stop, size: .small) { Task { await sync.stopSharing(note) } }
                .disabled(sync.isBusy)
        }
    }

    private var title: String {
        guard let title = note.title else { return String(localized: "A link made on another device") }
        return switch note.shows {
        case "space": String(localized: "All the notes of \(title)")
        case "project": String(localized: "The project \(title)")
        default: title
        }
    }

    private var detail: String {
        let end = switch note.over {
        case "ended": String(localized: "It ended: a note it showed was erased for good.")
        case "ending": String(localized: "A note it shows was erased for good. The link ends when the server answers.")
        default: note.expiresAt.map { String(localized: "Works until \(SyncText.date($0)).") } ?? String(localized: "Works until you stop it.")
        }
        let gone = note.over == nil && note.deleted == true ? [String(localized: "Something it shows is not here any more, and the link still shows it.")] : []
        return ((showsTitle ? [String(localized: "Made on \(SyncText.date(note.createdAt)).")] : []) + [end] + gone).joined(separator: " ")
    }
}
