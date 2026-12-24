import SwiftUI

/// Settings > Sync.
struct SyncSettingsView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if let sync = model.sync {
            SyncPane(sync: sync, spaces: model.sidebarSpaces.filter { !$0.isExample && !$0.isMissing }) { url in
                Task { await model.selectSpace(at: url) }
            }
            .task { await sync.watchDetails() }
        }
    }
}

/// The pane itself, over any model.
struct SyncPane: View {
    let sync: SyncModel
    let spaces: [SpaceItem]
    /// Opens a space in the main window.
    var open: (URL) -> Void = { _ in }
    @State var showsMore = false
    @State private var link = ""
    @Environment(\.kOverlays) private var overlays

    var body: some View {
        KSettingsPane {
            if sync.state == .serviceStopped {
                ServiceStoppedNotice()
            } else if sync.state == .loading {
                HStack(spacing: KSpace.x2) { KSpinner(); KExplanation(String(localized: "Loading sync")) }
            } else {
                notices
                mySpaces
                if !sync.elsewhere.isEmpty || !sync.carriedErrors.isEmpty { elsewhere }
                invitation
                if sync.isSetUp {
                    SyncPersonSection(sync: sync)
                    ForEach(sync.servers) { SyncDevicesSection(sync: sync, server: $0) }
                    if !sync.sharedNotes.isEmpty { links }
                }
                more
            }
        }
    }

    @ViewBuilder private var notices: some View {
        if let error = sync.errorMessage { KErrorText(error) }
        if sync.linksLeft > 0 {
            KBanner(.warning, title: String(localized: "\(sync.linksLeft) links go on working"),
                    message: String(localized: "They can't be ended from this Mac any more. Use the same server again with your recovery phrase to see them."), actionsBelow: false) {
                KButton(String(localized: "Done"), size: .small) { sync.linksLeft = 0 }
            }
        }
        if sync.newPhrase != nil {
            KBanner(.warning, title: String(localized: "Keep your recovery phrase"),
                    message: String(localized: "It opens your notes on another device, and only you have it."), actionsBelow: false) {
                KButton(String(localized: "See it"), size: .small) { overlays?.show(.phrase, of: sync) }
            }
        }
        if let problem = sync.status.error {
            KBanner(.error, title: String(localized: "Sync is stopped: its settings on this Mac cannot be read"),
                    message: String(localized: "Your notes are safe. See your recovery phrase and keep it, stop syncing, and set it up again with the phrase."), actionsBelow: true) {
                KButton(String(localized: "See the phrase"), icon: .key, size: .small) { overlays?.show(.phrase, of: sync) }
                KButton(String(localized: "Stop syncing"), size: .small) { overlays?.show(.stopAll, of: sync) }
            }
            .help(problem)
        }
        if sync.cloudCarrier != nil, let problem = sync.cloud.problem {
            KBanner(.warning, title: String(localized: "iCloud needs you"), message: problem, actionsBelow: true) {
                if sync.cloud.asksToStartAgain {
                    KButton(String(localized: "Start again"), icon: .refresh, size: .small) { confirmStartAgain() }.disabled(sync.isBusy)
                }
            }
        }
    }

    private var mySpaces: some View {
        KSettingsSection(String(localized: "Your devices")) {
            if sync.isSetUp {
                KButton(String(localized: "Sync now"), icon: .refresh, kind: .ghost, size: .small) { Task { await sync.syncNow() } }
                    .disabled(sync.isBusy)
            }
        } content: {
            if sync.cloud.isOffered {
                KExplanation(String(localized: "Turn on the spaces you want on your other devices, through your iCloud. They go locked: Apple cannot read them. Knode sends and brings changes while it is open."))
            } else {
                KSettingRow("iCloud", detail: String(localized: "This build of Knode does not have it. Your spaces can go through a folder or a server, in More ways.")) {
                    KChip(String(localized: "Not in this build"))
                }
            }
            if spaces.isEmpty { KExplanation(String(localized: "There are no spaces on this Mac yet.")) }
            ForEach(spaces) { item in
                KHairline()
                SyncSpaceRow(sync: sync, item: item)
            }
        }
    }

    private var elsewhere: some View {
        KSettingsSection(String(localized: "Not on this Mac"), highlighted: sync.elsewhere.contains(where: \.canBring)) {
            KExplanation(String(localized: "Spaces of yours that are on your other devices, or that someone shares with you."))
            ForEach(sync.elsewhere) { space in
                KHairline()
                CarriedSpaceRow(sync: sync, space: space, open: open)
            }
            ForEach(sync.carriedErrors.sorted { $0.key < $1.key }, id: \.key) { id, error in
                KHairline()
                KSettingRow(sync.carrier(id).map(sync.placeName(of:)) ?? "", detail: error) { KIcon(.warning, size: .sm) }
            }
        }
    }

    private var invitation: some View {
        KSettingsSection(String(localized: "Invitations")) {
            KSettingRow(String(localized: "Someone sent you a link"), detail: String(localized: "Open it here to go into the space they share.")) {
                KTextField(String(localized: "Paste the link"), text: $link, size: .small) { openLink() }.frame(width: 200)
                KButton(String(localized: "Open"), kind: .primary, size: .small) { openLink() }.disabled(link.isEmpty)
            }
        }
    }

    private func openLink() {
        guard !link.isEmpty else { return }
        overlays?.show(.open(OpenInviteModel(link: link, sync: sync)), of: sync)
        link = ""
    }

    private var links: some View {
        KSettingsSection(String(localized: "Links anyone can open")) {
            KExplanation(String(localized: "Whoever has one of these links can read what it shows, without an account. Stopping one does not take back what somebody already opened."))
            if sync.sharedNotes.contains(where: { $0.unchecked != nil }) { UncheckedLinksNote() }
            ForEach(sync.sharedNotes) { note in
                KHairline()
                SharedNoteRow(sync: sync, note: note)
            }
            ErasedEndsLinksNote()
        }
    }

    private var more: some View {
        VStack(alignment: .leading, spacing: KSpace.x3) {
            KButton(String(localized: "More ways"), icon: showsMore ? .up : .down, kind: .ghost, size: .small) { showsMore.toggle() }
                .accessibilityValue(showsMore ? String(localized: "Expanded") : String(localized: "Collapsed"))
            if showsMore { SyncPlacesSection(sync: sync) }
        }
    }

    private func confirmStartAgain() {
        let other = sync.cloud.state == .needsAttention(.otherAccount)
        overlays?.confirmation = KConfirmation(
            title: other ? String(localized: "Use the Apple Account of now?") : String(localized: "Put your notes in iCloud again?"),
            message: other
                ? String(localized: "Knode copies the spaces that sync to the iCloud of the account this Mac uses now. They also stay in the other one.")
                : String(localized: "Knode copies the spaces that sync to your iCloud again, and your other devices go on with them."),
            confirmTitle: String(localized: "Start again")
        ) { [sync] in Task { await sync.startCloudAgain() } }
    }
}

/// A space of this Mac: whether it goes to the other devices, and how it is doing.
private struct SyncSpaceRow: View {
    let sync: SyncModel
    let item: SpaceItem
    @Environment(\.kOverlays) private var overlays

    var body: some View {
        let entry = sync.entry(for: item.url)
        let name = item.icon.map { "\($0) \(item.name)" } ?? item.name
        if let entry, !sync.goesThroughCloud(entry) || !sync.cloud.isOffered {
            let sign = sync.sign(of: entry)
            KSettingRow(name, detail: [sync.carrier(entry.carrier).map { String(localized: "Through \(sync.placeName(of: $0)).") }, sign.detail].compactMap { $0 }.joined(separator: " ")) {
                SyncChip(sign: sign)
            }
        } else if sync.cloud.isOffered {
            KSettingToggle(name, detail: entry.map { sync.sign(of: $0).detail } ?? String(localized: "Only on this Mac."), isOn: Binding(
                get: { entry != nil },
                set: { on in on ? turnOn() : SyncConfirmations.stop(item.url, name: item.name, sync: sync, overlays: overlays) }
            ))
            .disabled(sync.isBusy)
            .accessibilityHint(String(localized: "On your other devices, through iCloud"))
        } else {
            KSettingRow(name, detail: String(localized: "Only on this Mac.")) {
                AddToPlaceMenu(sync: sync, space: item.url)
            }
        }
    }

    private func turnOn() {
        // The first time says what it means; after that, one switch is enough.
        if sync.cloudCarrier == nil {
            overlays?.show(.cloud(item.url), of: sync)
        } else {
            Task { _ = await sync.turnOnCloud(for: item.url) }
        }
    }
}

/// The folders and servers a space can go through.
struct AddToPlaceMenu: View {
    let sync: SyncModel
    let space: URL

    var body: some View {
        let places = sync.folders + sync.servers
        if !places.isEmpty {
            KMenuButton(style: .secondary) {
                places.map { place in
                    .action(String(localized: "Through \(sync.placeName(of: place))"), icon: place.isServer ? .web : .folder) {
                        Task { await sync.add(space, to: place.id) }
                    }
                }
            } label: {
                HStack(spacing: KSpace.x1) { Text("Sync").font(KFont.ui(12, .medium)); KIcon(.down, size: .xs) }
            }
            .disabled(sync.isBusy)
        }
    }
}

@MainActor
enum SyncConfirmations {
    static func stop(_ space: URL, name: String, sync: SyncModel, overlays: KOverlays?) {
        overlays?.confirmation = KConfirmation(
            title: String(localized: "Stop syncing \(name) on this Mac?"),
            message: String(localized: "Its notes stay here and on your other devices. What you change here no longer reaches them, and what changes there no longer comes."),
            confirmTitle: String(localized: "Stop syncing")
        ) { Task { await sync.remove(space) } }
    }
}

/// A space that is elsewhere: to bring here, or waiting for someone's yes.
private struct CarriedSpaceRow: View {
    let sync: SyncModel
    let space: CarriedSpace
    let open: (URL) -> Void

    var body: some View {
        if space.waiting == true {
            KSettingRow(String(localized: "A space shared with you"), detail: String(localized: "Waiting to be let in. If they ask for your code, it is \(sync.status.code ?? "").")) {
                KChip(String(localized: "Waiting"))
            }
        } else if space.refused == true {
            KSettingRow(String(localized: "A space shared with you"), detail: String(localized: "You were not let in. If it was a mistake, ask for another link.")) {
                KChip(String(localized: "Not let in"), icon: .close)
            }
        } else {
            KSettingRow(space.name, detail: detail) {
                KButton(String(localized: "Bring to this Mac"), icon: .import, kind: .primary, size: .small) {
                    Task { if let url = await sync.bring(space) { open(url) } }
                }
                .disabled(sync.isBusy)
            }
        }
    }

    private var detail: String {
        let place = sync.carrier(space.carrier).map { String(localized: "Through \(sync.placeName(of: $0)).") }
        let role = space.role.flatMap(SyncRole.init).flatMap { $0 == .owner ? nil : $0.detail }
        return [place, role].compactMap { $0 }.joined(separator: " ")
    }
}

/// The code of the person, their phrase and their name.
private struct SyncPersonSection: View {
    let sync: SyncModel
    @State private var typed: [String: String] = [:]
    @Environment(\.kOverlays) private var overlays

    var body: some View {
        KSettingsSection(String(localized: "You")) {
            KSettingRow(String(localized: "Recovery phrase"), detail: phraseDetail) {
                KButton(String(localized: "Show"), icon: .show, size: .small) { overlays?.show(.phrase, of: sync) }
            }
            if !sync.servers.isEmpty {
                if let code = sync.status.code {
                    KHairline()
                    KSettingRow(String(localized: "Your code"), detail: String(localized: "When someone lets you into a space, they may ask for it to be sure it is you.")) {
                        CompareCode(code: code, size: 13)
                        CopyButton(text: code)
                    }
                }
                ForEach(sync.servers) { server in
                    let name = Binding(get: { typed[server.id] ?? sync.names[server.id] ?? "" }, set: { typed[server.id] = $0 })
                    KHairline()
                    KSettingRow(String(localized: "Your name"), detail: String(localized: "What people see on \(sync.placeName(of: server)).")) {
                        KTextField(String(localized: "Name"), text: name, size: .small) { save(name.wrappedValue, in: server) }.frame(width: 170)
                        KButton(String(localized: "Save"), size: .small) { save(name.wrappedValue, in: server) }
                            .disabled(sync.isBusy || typed[server.id] == nil || typed[server.id] == sync.names[server.id])
                    }
                }
            }
        }
    }

    private var phraseDetail: String {
        sync.cloudCarrier == nil
            ? String(localized: "24 words that open your notes on another device. Keep them somewhere safe: nobody can give them back to you.")
            : String(localized: "24 words that open your notes on another device. They are in your iCloud Keychain. Keep them somewhere else too, in case you lose all your devices.")
    }

    private func save(_ name: String, in server: SyncCarrier) {
        Task {
            await sync.rename(to: name, in: server.id)
            if sync.errorMessage == nil { typed[server.id] = nil }
        }
    }
}

private struct SyncDevicesSection: View {
    let sync: SyncModel
    let server: SyncCarrier
    @Environment(\.kOverlays) private var overlays

    var body: some View {
        if let devices = sync.devices[server.id], !devices.isEmpty {
            KSettingsSection(String(localized: "Your devices on \(sync.placeName(of: server))")) {
                ForEach(Array(devices.enumerated()), id: \.element.id) { index, device in
                    if index > 0 { KHairline() }
                    KSettingRow(device.name, detail: detail(device)) {
                        if device.current {
                            KChip(String(localized: "This Mac"), kind: .accent)
                        } else {
                            KButton(String(localized: "Sign out"), size: .small) { confirmSignOut(device) }.disabled(sync.isBusy)
                        }
                    }
                }
            }
        }
    }

    private func detail(_ device: SyncDevice) -> String {
        let since = String(localized: "Since \(SyncText.date(device.createdAt)).")
        guard !device.current, let seen = device.lastSeenAt else { return since }
        return since + " " + String(localized: "Last seen \(SyncText.ago(milliseconds: seen * 1000)).")
    }

    private func confirmSignOut(_ device: SyncDevice) {
        overlays?.confirmation = KConfirmation(
            title: String(localized: "Sign \(device.name) out?"),
            message: String(localized: "It stops syncing and keeps the notes it has. Whoever can unlock it can come back in. If it was stolen, move your spaces to a new account: invite it as admin from here, make it the owner, and take this one out from there."),
            confirmTitle: String(localized: "Sign out"), isDestructive: true
        ) { [sync, server] in Task { await sync.signOut(device, of: server.id) } }
    }
}

/// The folders and servers this Mac uses, and adding one. Folded: most people need none.
private struct SyncPlacesSection: View {
    let sync: SyncModel
    @Environment(\.kOverlays) private var overlays

    var body: some View {
        KSettingsSection(String(localized: "Folders and servers")) {
            ForEach(sync.status.carriers) { carrier in
                KSettingRow(sync.placeName(of: carrier), detail: detail(carrier)) {
                    if carrier.isServer {
                        KButton(String(localized: "Delete my account"), kind: .ghost, size: .small) { confirmDeleteAccount(carrier) }.disabled(sync.isBusy)
                    }
                    KButton(String(localized: "Stop using it"), size: .small) { confirmRemove(carrier) }.disabled(sync.isBusy)
                }
                KHairline()
            }
            KSettingRow(String(localized: "A folder"), detail: String(localized: "A disk or a folder that your devices share. What Knode writes there is locked.")) {
                KButton(String(localized: "Choose"), icon: .folder, size: .small) {
                    if let url = SpacePanels.chooseFolder(startingAt: FileManager.default.homeDirectoryForCurrentUser) {
                        overlays?.show(.folder(url, hasPhrase: false), of: sync)
                    }
                }
            }
            KHairline()
            KSettingRow(String(localized: "A Knode server"), detail: String(localized: "For sharing spaces with people, and for devices without iCloud. You or someone you trust runs it.")) {
                KButton(String(localized: "Connect"), icon: .web, size: .small) { overlays?.show(.server(space: nil, hasPhrase: false), of: sync) }
            }
            if !sync.isSetUp, sync.status.phraseKept == true {
                KHairline()
                KSettingRow(String(localized: "Your recovery phrase"), detail: String(localized: "Nothing syncs, and this Mac keeps it to come back.")) {
                    KButton(String(localized: "See it"), icon: .key, size: .small) { overlays?.show(.phrase, of: sync) }
                    KButton(String(localized: "Forget it"), kind: .ghost, size: .small) { overlays?.show(.stopAll, of: sync) }.disabled(sync.isBusy)
                }
            }
            if sync.isSetUp {
                KHairline()
                KSettingRow(String(localized: "Stop everything"), detail: String(localized: "Nothing syncs on this Mac any more. Your notes stay.")) {
                    KButton(String(localized: "Stop syncing"), icon: .stop, kind: .destructive, size: .small) { overlays?.show(.stopAll, of: sync) }
                        .disabled(sync.isBusy)
                }
            }
        }
    }

    private func detail(_ carrier: SyncCarrier) -> String {
        if let error = carrier.error { return SyncText.error(kind: carrier.errorKind, message: error) }
        let count = sync.status.spaces.filter { $0.carrier == carrier.id }.count
        return String(localized: "\(count) spaces of this Mac go through here.")
    }

    private func confirmRemove(_ carrier: SyncCarrier) {
        let isLast = sync.status.carriers.count == 1
        let links = carrier.links ?? 0
        let stays = isLast ? String(localized: "Its spaces stop syncing here, and their notes stay on this Mac and there. This Mac keeps your recovery phrase, to come back.")
            : String(localized: "The spaces that go through it stop syncing here. Their notes stay on this Mac and there, and your other spaces go on as they are.")
        let endAndRemove: @MainActor () -> Void = { [sync] in
            Task { _ = await sync.removeCarrier(carrier, endingLinks: true) }
        }
        overlays?.confirmation = KConfirmation(
            title: String(localized: "Stop using \(sync.placeName(of: carrier)) on this Mac?"),
            message: links > 0 ? stays + " " + LinksThatStay.warning(links) : stays,
            confirmTitle: String(localized: "Stop using it"), isDestructive: true,
            other: links > 0 ? (title: String(localized: "End the links and stop"), run: endAndRemove) : nil
        ) { [sync] in Task { await sync.removeCarrier(carrier) } }
    }

    private func confirmDeleteAccount(_ carrier: SyncCarrier) {
        overlays?.confirmation = KConfirmation(
            title: String(localized: "Delete your account on \(sync.placeName(of: carrier))?"),
            message: String(localized: "The spaces only you are in are deleted there for good, and you leave those of other people. The copies on your devices stay and stop syncing."),
            confirmTitle: String(localized: "Delete my account"), isDestructive: true, confirmIcon: .delete
        ) { [sync, overlays] in
            Task {
                guard await !sync.deleteAccount(on: carrier), sync.wouldLose else { return }
                overlays?.confirmation = KConfirmation(
                    title: String(localized: "Delete it and lose what is only there?"), message: sync.errorMessage ?? "",
                    confirmTitle: String(localized: "Delete my account anyway"), isDestructive: true, confirmIcon: .delete
                ) { Task { await sync.deleteAccount(on: carrier, anyway: true) } }
            }
        }
    }
}
