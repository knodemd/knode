import SwiftUI

/// Settings > Devices.
struct DevicesSettingsView: View {
    @Environment(AppModel.self) private var model
    @Environment(AgentsModel.self) private var agents

    var body: some View {
        if let sync = model.sync, let devices = model.devices {
            DevicesPane(devices: devices, spaces: model.sidebarSpaces.filter { !$0.isExample && !$0.isMissing },
                        connect: { model.connectDevice(agents: agents) }, open: { url in Task { await model.selectSpace(at: url) } })
                .task { await sync.watchDetails() }
                .task { await devices.watch() }
        }
    }
}

/// The pane itself, over any model.
struct DevicesPane: View {
    let devices: DevicesModel
    let spaces: [SpaceItem]
    /// Starts connecting a device, in a sheet.
    var connect: () -> ConnectDeviceModel? = { nil }
    /// Opens a space in the main window.
    var open: (URL) -> Void = { _ in }
    @State var showsAdvanced = false
    @Environment(\.kOverlays) private var overlays
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var sync: SyncModel { devices.sync }
    /// What waits to be brought here. What someone else shares waits in Sharing.
    private var elsewhereMine: [CarriedSpace] { sync.elsewhere.filter { !$0.isOfOthers } }

    var body: some View {
        KSettingsPane {
            if sync.state == .serviceStopped {
                ServiceStoppedNotice()
            } else if sync.state == .loading {
                HStack(spacing: KSpace.x2) { KSpinner(); KExplanation(String(localized: "Loading your devices")) }
            } else {
                notices
                ConnectSection(devices: devices, connect: showConnect)
                if let list = devices.list, !list.devices.isEmpty || list.silent?.isEmpty == false { DeviceListSection(devices: devices, list: list) }
                mySpaces
                if !elsewhereMine.isEmpty || !sync.carriedErrors.isEmpty { elsewhere }
                advanced
            }
        }
        .task(id: SettingsTarget.shared.moves) {
            // A setting that is under Advanced was looked for.
            if SettingsTarget.shared.group == SyncPlacesSection.title, !showsAdvanced { showsAdvanced = true }
        }
    }

    private func showConnect() {
        guard let model = connect() else { return }
        overlays?.show(.connectDevice(model), of: sync)
    }

    @ViewBuilder private var notices: some View {
        if let error = sync.errorMessage ?? devices.errorMessage { KErrorText(error) }
        LinksLeftNotice(sync: sync)
        if sync.phraseToKeep, sync.isSetUp {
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
        KSettingsSection(String(localized: "Your spaces")) {
            if sync.isSetUp {
                KButton(String(localized: "Sync now"), icon: .refresh, kind: .ghost, size: .small) { Task { await sync.syncNow() } }
                    .disabled(sync.isBusy)
            }
        } content: {
            if spaces.isEmpty {
                KExplanation(String(localized: "There are no spaces on this Mac yet."))
            } else if sync.usualPlace == nil, !sync.cloud.isOffered {
                KExplanation(String(localized: "They are only on this Mac. Connect a device and choose which ones it gets."))
            } else {
                KExplanation(String(localized: "The ones that are on go to your devices. They travel locked, and only your devices can read them."))
            }
            ForEach(spaces) { item in
                KHairline()
                SyncSpaceRow(sync: sync, item: item)
            }
        }
    }

    private var elsewhere: some View {
        KSettingsSection(String(localized: "Not on this Mac"), highlighted: elsewhereMine.contains(where: \.canBring)) {
            KExplanation(String(localized: "Spaces of yours that are on your other devices."))
            ForEach(elsewhereMine) { space in
                KHairline()
                CarriedSpaceRow(sync: sync, space: space, open: open)
            }
            ForEach(sync.carriedErrors.sorted { $0.key < $1.key }, id: \.key) { id, error in
                KHairline()
                KSettingRow(sync.carrier(id).map(sync.placeName(of:)) ?? "", detail: error) { KIcon(.warning, size: .sm) }
            }
        }
    }

    private var advanced: some View {
        VStack(alignment: .leading, spacing: KSpace.x3) {
            KButton(String(localized: "Advanced"), icon: showsAdvanced ? .up : .down, kind: .ghost, size: .small) {
                withAnimation(KMotion.animation(reduceMotion: reduceMotion)) { showsAdvanced.toggle() }
            }
            .accessibilityValue(showsAdvanced ? String(localized: "Expanded") : String(localized: "Collapsed"))
            if showsAdvanced { SyncPlacesSection(sync: sync).transition(.opacity) }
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

/// Connecting a device, or what is missing for it.
private struct ConnectSection: View {
    let devices: DevicesModel
    let connect: () -> Void
    @Environment(\.kOverlays) private var overlays
    @Environment(\.kTheme) private var theme

    var body: some View {
        KSettingsSection(String(localized: "Connect a device"), highlighted: true) {
            HStack(alignment: .center, spacing: KSpace.x4) {
                KIcon(.phone, size: .xl, color: theme.mark).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Your notes, also on your iPhone").font(KFont.ui(15, .semibold)).foregroundStyle(theme.fg)
                    KExplanation(String(localized: "Show a code here, scan it with your iPhone or paste it on another computer, and the spaces you choose go there."))
                }
                if devices.host?.isBlocked != true {
                    KButton(String(localized: "Connect a device"), icon: .add, kind: .primary, action: connect)
                }
            }
            if let host = devices.host, host.isBlocked {
                KHairline()
                HostAdvice(devices: devices, host: host) { await devices.checkHost() }
            } else if let host = devices.host, host.isThisMac, !host.ready {
                KHairline()
                KWarningText(String(localized: "Your other devices can't reach this Mac now. Knode tries again by itself."))
                HStack {
                    KButton(String(localized: "Try now"), icon: .refresh, size: .small) { Task { await devices.startAgain() } }.disabled(devices.isBusy)
                    if devices.isBusy { KSpinner() }
                }
                .help(host.error ?? "")
            }
            KHairline()
            KSettingRow(String(localized: "This Mac joins another"), detail: String(localized: "If another computer of yours has Knode, paste here the code it shows.")) {
                KButton(String(localized: "Paste a code"), icon: .paste, size: .small) {
                    overlays?.show(.joinDevice(JoinDeviceModel(devices: devices)), of: devices.sync)
                }
            }
        }
    }
}

/// What to do before a device can be connected, with a way on from it.
struct HostAdvice: View {
    let devices: DevicesModel
    let host: DevicesHost
    let check: () async -> Void
    @Environment(\.openURL) private var openURL

    static let download = URL(string: "https://tailscale.com/download")!

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x3) {
            KWarningText(DevicesText.advice(of: host))
            HStack(spacing: KSpace.x2) {
                if host.readiness == "tailscale_missing" {
                    KButton(String(localized: "Get Tailscale"), icon: .web, kind: .primary, size: .small) { openURL(Self.download) }
                }
                KButton(String(localized: "Check again"), icon: .refresh, size: .small) { Task { await check() } }.disabled(devices.isChecking)
                if devices.isChecking { KSpinner() }
                Spacer(minLength: 0)
            }
        }
    }
}

/// Every device of the person, this one first.
private struct DeviceListSection: View {
    let devices: DevicesModel
    let list: DeviceList

    var body: some View {
        KSettingsSection(String(localized: "Your devices")) {
            ForEach(Array(list.devices.enumerated()), id: \.element.id) { index, device in
                if index > 0 { KHairline() }
                DeviceRow(devices: devices, device: device)
            }
            ForEach(list.silent ?? [], id: \.carrier) { server in
                if !list.devices.isEmpty { KHairline() }
                KExplanation(String(localized: "\(SyncModel.host(server.url)) does not answer now, so devices may be missing here."))
            }
        }
    }
}

private struct DeviceRow: View {
    let devices: DevicesModel
    let device: DeviceList.Device
    @State private var name: String?
    @Environment(\.kOverlays) private var overlays
    @Environment(\.kTheme) private var theme

    var body: some View {
        HStack(spacing: KSpace.x3) {
            KIcon(DevicesText.glyph(of: device.name), size: .md, color: device.current ? theme.mark : theme.muted)
                .frame(width: 24).accessibilityHidden(true)
            if let name {
                KTextField(String(localized: "Name"), text: Binding(get: { name }, set: { self.name = $0 }), size: .small) { save() }
                KButton(String(localized: "Cancel"), kind: .ghost, size: .small) { self.name = nil }
                KButton(String(localized: "Save"), kind: .primary, size: .small) { save() }
                    .disabled(devices.isBusy || SyncModel.trimmed(name) == nil)
            } else {
                KSettingText(title: device.name, detail: device.current ? nil : DevicesText.seen(device))
                if device.current { KChip(String(localized: "This Mac"), kind: .accent) }
                KIconButton(.edit, title: String(localized: "Rename \(device.name)"), size: .small) { name = device.name }
                if !device.current {
                    KButton(String(localized: "Remove"), size: .small) { confirmRemove() }.disabled(devices.isBusy)
                }
            }
        }
        .frame(minHeight: 32)
    }

    private func save() {
        guard let name else { return }
        Task { if await devices.rename(device, to: name) { self.name = nil } }
    }

    private func confirmRemove() {
        overlays?.confirmation = KConfirmation(
            title: String(localized: "Remove \(device.name)?"),
            message: String(localized: "It stops syncing, and the notes it has stay on it. Whoever has that device or your recovery phrase can bring it back in. If it was stolen, move your spaces to a new account: invite it as admin from here, make it the owner, and take this one out from there."),
            confirmTitle: String(localized: "Remove"), isDestructive: true
        ) { [devices, device] in Task { await devices.remove(device) } }
    }
}

/// A space of this Mac: whether it goes to the other devices, and how it is doing.
private struct SyncSpaceRow: View {
    let sync: SyncModel
    let item: SpaceItem
    @Environment(\.kOverlays) private var overlays

    var body: some View {
        let entry = sync.entry(for: item.url)
        KSettingToggle(item.icon.map { "\($0) \(item.name)" } ?? item.name, detail: detail(entry), isOn: Binding(
            get: { entry != nil },
            set: { on in on ? turnOn() : SyncConfirmations.stop(item.url, name: item.name, sync: sync, overlays: overlays) }
        ))
        .disabled(sync.isBusy || (entry == nil && sync.usualPlace == nil && !sync.cloud.isOffered))
        .accessibilityHint(String(localized: "On your other devices"))
    }

    private func detail(_ entry: SyncedSpace?) -> String {
        guard let entry else { return String(localized: "Only on this Mac.") }
        // How it goes matters only when they do not all go the same way.
        let place = sync.status.carriers.count > 1 ? sync.carrier(entry.carrier).map { String(localized: "Through \(sync.placeName(of: $0)).") } : nil
        return [place, sync.sign(of: entry).detail].compactMap { $0 }.joined(separator: " ")
    }

    private func turnOn() {
        if let place = sync.usualPlace, place.id != sync.cloudCarrier?.id {
            Task { await sync.add(item.url, to: place.id) }
        } else if sync.cloudCarrier == nil {
            // The first time says what it means; after that, one switch is enough.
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
struct CarriedSpaceRow: View {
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

/// The ways the spaces go and the recovery phrase. Folded: most people need none of it.
private struct SyncPlacesSection: View {
    let sync: SyncModel
    @Environment(\.kOverlays) private var overlays

    static var title: String { String(localized: "Folders and servers") }

    var body: some View {
        KSettingsSection(Self.title) {
            if sync.isSetUp {
                KSettingRow(String(localized: "Recovery phrase"), detail: phraseDetail) {
                    KButton(String(localized: "Show"), icon: .show, size: .small) { overlays?.show(.phrase, of: sync) }
                }
                KHairline()
            }
            if sync.cloudCarrier == nil {
                KSettingRow("iCloud", detail: sync.cloud.isOffered
                    ? String(localized: "Your spaces can also go through your iCloud, locked: Apple cannot read them. They move while Knode is open.")
                    : String(localized: "This build of Knode does not have it.")) {
                    if sync.cloud.isOffered {
                        KButton(String(localized: "Turn on"), icon: .cloud, size: .small) { overlays?.show(.cloud(nil), of: sync) }.disabled(sync.isBusy)
                    } else {
                        KChip(String(localized: "Not in this build"))
                    }
                }
                KHairline()
            }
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

    private var phraseDetail: String {
        sync.cloudCarrier == nil
            ? String(localized: "24 words that open your notes on another device. Keep them somewhere safe: nobody can give them back to you.")
            : String(localized: "24 words that open your notes on another device. They are in your iCloud Keychain. Keep them somewhere else too, in case you lose all your devices.")
    }

    private func detail(_ carrier: SyncCarrier) -> String {
        if let error = carrier.error { return SyncText.error(kind: carrier.errorKind, message: error) }
        let count = sync.status.spaces.filter { $0.carrier == carrier.id }.count
        let spaces = String(localized: "\(count) spaces of this Mac go through here.")
        return sync.hosting?.isHost == true && sync.hosting?.host?.carrier == carrier.id
            ? String(localized: "It runs on this Mac, for your devices only.") + " " + spaces : spaces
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
