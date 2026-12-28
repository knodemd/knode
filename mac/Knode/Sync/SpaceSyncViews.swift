import SwiftUI

/// The sync of one space and the people in it, as a sheet: from the Space menu and the space's
/// context menu.
struct SpaceSyncSheet: View {
    @Environment(AppModel.self) private var model
    let url: URL

    var body: some View {
        KSheetSurface(width: 600) {
            KSheetTitle(kicker: String(localized: "Sync and people"), title: name, close: close)
            if let sync = model.sync {
                KScrollView { SpaceSyncForm(sync: sync, space: url, name: name).padding(.trailing, KSpace.x2) }
                    .frame(height: 440)
            }
            HStack {
                Spacer()
                KButton(String(localized: "Done"), icon: .done, kind: .primary, action: close).keyboardShortcut(.defaultAction)
            }
        }
        .knodeTheme()
    }

    private var name: String { model.sidebarSpaces.first { $0.url == url }?.name ?? url.deletingPathExtension().lastPathComponent }
    private func close() { if model.sheet != nil { model.sheet = nil } }
}

/// What a space does with other devices and other people.
struct SpaceSyncForm: View {
    let sync: SyncModel
    let space: URL
    let name: String
    @Environment(\.kOverlays) private var overlays

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x6) {
            if sync.state == .serviceStopped {
                ServiceStoppedNotice()
            } else {
                if let error = sync.errorMessage { KErrorText(error) }
                KSettingsSection(String(localized: "Sync")) { syncRows }
                if sync.server(for: space) != nil, sync.entry(for: space)?.isGone != true {
                    PeopleForm(sync: sync, space: space, name: name).id(space)
                } else if sync.entry(for: space)?.isGone != true {
                    KSettingsSection(String(localized: "People")) { shareRow }
                }
                if !sync.sharesNotes.isEmpty { SpaceLinksSection(sync: sync, space: space, name: name) }
            }
        }
    }

    @ViewBuilder private var syncRows: some View {
        if let entry = sync.entry(for: space) {
            let sign = sync.sign(of: entry)
            KSettingRow(sync.carrier(entry.carrier).map { String(localized: "Through \(sync.placeName(of: $0))") } ?? name, detail: sign.detail) {
                SyncChip(sign: sign)
                KButton(entry.isGone ? String(localized: "Take it off sync") : String(localized: "Stop syncing"), size: .small) {
                    if entry.isGone { Task { await sync.remove(space) } } else { SyncConfirmations.stop(space, name: name, sync: sync, overlays: overlays) }
                }
                .disabled(sync.isBusy)
            }
            if entry.isGone { KExplanation(String(localized: "Once it is off sync, you can go on writing in it on your own.")) }
            if entry.refused?.isEmpty == false || entry.snapshotRefused != nil {
                HStack {
                    CopyButton(title: String(localized: "Copy the details"), text: ((entry.refused ?? []) + [entry.snapshotRefused].compactMap { $0 }).joined(separator: "\n"))
                    Spacer()
                }
            }
            if let notes = entry.keptNotes, !notes.isEmpty {
                KHairline()
                KExplanation(SyncText.erasedElsewhere(notes))
                HStack(spacing: KSpace.x2) {
                    KButton(String(localized: "Show my copy"), icon: .show, size: .small) {
                        overlays?.recentlyDeleted = space
                        Task { await sync.keptSeen(notes.map(\.id), in: space) }
                    }
                    KButton(String(localized: "Got it"), kind: .ghost, size: .small) { Task { await sync.keptSeen(notes.map(\.id), in: space) } }
                    Spacer()
                }
            }
            ForEach(SyncText.notices(of: entry), id: \.self) { notice in
                KHairline()
                KExplanation(notice)
            }
            if entry.person == .reader {
                KHairline()
                KExplanation(String(localized: "You can only read this space. Whoever runs it can change that."))
            }
        } else {
            KSettingRow(String(localized: "Only on this Mac"), detail: sync.cloud.isOffered
                ? String(localized: "Turn on iCloud to have it on your other devices.")
                : String(localized: "This build of Knode does not have iCloud. It can go through a folder or a server, in Settings, under Devices.")) {
                AddToPlaceMenu(sync: sync, space: space)
                if sync.cloud.isOffered {
                    KButton(String(localized: "Turn on iCloud"), icon: .cloud, kind: .primary, size: .small) {
                        if sync.cloudCarrier == nil {
                            overlays?.show(.cloud(space), of: sync)
                        } else {
                            Task { _ = await sync.turnOnCloud(for: space) }
                        }
                    }
                    .disabled(sync.isBusy)
                }
            }
        }
    }

    /// A space that is not on a server has no people: what it takes to share it.
    @ViewBuilder private var shareRow: some View {
        if sync.entry(for: space) != nil {
            KSettingRow(String(localized: "Only you"), detail: String(localized: "People share a space through a Knode server, and a space has one way at a time. To move it: wait until it is up to date on all your devices, stop syncing it on each one, and then put it on the server from here.")) { EmptyView() }
        } else {
            KSettingRow(String(localized: "Only you"), detail: String(localized: "People share a space through a Knode server.")) {
                if sync.servers.count == 1, let server = sync.servers.first {
                    KButton(String(localized: "Put it on \(sync.placeName(of: server))"), icon: .people, size: .small) { Task { await sync.add(space, to: server.id) } }
                        .disabled(sync.isBusy)
                } else if sync.servers.isEmpty {
                    KButton(String(localized: "Invite someone"), icon: .people, size: .small) { overlays?.show(.server(space: space, hasPhrase: false), of: sync) }
                }
            }
        }
    }
}

/// The people of a space on a server: who is in, who waits, the invitations, and the ways out.
struct PeopleForm: View {
    let name: String
    @State private var team: TeamModel
    @Environment(\.kOverlays) private var overlays

    init(sync: SyncModel, space: URL, name: String) {
        self.name = name
        _team = State(initialValue: TeamModel(space: space, sync: sync))
    }

    init(team: TeamModel, name: String) {
        self.name = name
        _team = State(initialValue: team)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x6) {
            if team.team == nil, let error = team.errorMessage {
                KErrorText(error)
            } else if team.team == nil {
                HStack(spacing: KSpace.x2) { KSpinner(); KExplanation(String(localized: "Loading people")) }
            } else {
                if let error = team.errorMessage { KErrorText(error) }
                if team.mine.managesPeople, !team.waiting.isEmpty { waiting }
                people
                if team.mine.managesPeople, !team.invites.isEmpty { invites }
                if team.mine.managesPeople, let key = team.sync.entry(for: team.space)?.keysMissing?.first { missingKey(key) }
                ways
            }
        }
        .task { await team.watch() }
    }

    private var waiting: some View {
        KSettingsSection(String(localized: "Waiting for you to let them in"), highlighted: true) {
            KExplanation(String(localized: "Knode could not check that they had your link. Compare their code with them before you let them in."))
            ForEach(team.waiting) { person in
                KHairline()
                KSettingRow(person.title, detail: person.name.isEmpty ? nil : person.code) {
                    KButton(String(localized: "Do not let in"), kind: .ghost, size: .small) { Task { await team.refuse(person) } }
                        .disabled(team.isBusy)
                    KButton(String(localized: "Let in"), icon: .done, kind: .primary, size: .small) { overlays?.show(.compare(team, person, .letIn), of: team.sync) }
                        .disabled(team.isBusy)
                }
            }
        }
    }

    private var people: some View {
        KSettingsSection(String(localized: "People")) {
            if team.mine.managesPeople {
                KButton(String(localized: "Invite someone"), icon: .add, kind: .ghost, size: .small) { overlays?.show(.invite(team), of: team.sync) }
                    .disabled(team.isBusy)
            }
        } content: {
            ForEach(Array(team.members.enumerated()), id: \.element.id) { index, person in
                if index > 0 { KHairline() }
                PersonRow(team: team, person: person)
            }
            if team.members.count == 1 {
                KExplanation(String(localized: "Only you are in it for now."))
            } else {
                LinksOfOthersNote()
            }
        }
    }

    private var invites: some View {
        KSettingsSection(String(localized: "Links nobody has used")) {
            ForEach(Array(team.invites.enumerated()), id: \.element.id) { index, invite in
                if index > 0 { KHairline() }
                KSettingRow(SyncRole(rawValue: invite.role)?.title ?? invite.role, detail: String(localized: "Works until \(SyncText.date(invite.expiresAt)).")) {
                    KButton(String(localized: "Cancel the link"), size: .small) { Task { await team.cancel(invite) } }
                        .disabled(team.isBusy)
                }
            }
        }
    }

    private func missingKey(_ key: SyncedSpace.MissingKey) -> some View {
        KSettingsSection(String(localized: "A key is missing"), highlighted: true) {
            KSettingRow(String(localized: "Change the key"), detail: SyncText.missingKey(key) + " " + String(localized: "If they cannot help, change it: what comes next opens again.")) {
                KButton(String(localized: "Change the key"), icon: .key, size: .small) { Task { await team.changeKey() } }
                    .disabled(team.isBusy)
            }
        }
    }

    private var ways: some View {
        KSettingsSection(String(localized: "Leave or delete")) {
            KSettingRow(String(localized: "Leave the space"), detail: team.canLeave
                ? String(localized: "Your copy stays on this Mac and stops syncing.")
                : String(localized: "A space always has an owner. Pass it on to someone first, or delete it.")) {
                KButton(String(localized: "Leave"), size: .small, action: confirmLeave).disabled(!team.canLeave || team.isBusy)
            }
            if team.mine == .owner {
                KHairline()
                KSettingRow(String(localized: "Delete it from the server"), detail: String(localized: "For everyone and for good. Each person keeps the copy they have.")) {
                    KButton(String(localized: "Delete"), icon: .delete, kind: .destructive, size: .small) {
                        overlays?.show(.deleteSpace(team.space, name: name), of: team.sync)
                    }
                    .disabled(team.isBusy)
                }
            }
        }
    }

    private func confirmLeave() {
        let (sync, space) = (team.sync, team.space)
        overlays?.confirmation = KConfirmation(
            title: String(localized: "Leave \(name)?"),
            message: String(localized: "Your copy stays on this Mac, stops syncing and is yours to change. To come back you need another invitation."),
            confirmTitle: String(localized: "Leave"), isDestructive: true
        ) { Task { await sync.leave(space) } }
    }
}

private struct PersonRow: View {
    let team: TeamModel
    let person: TeamPerson
    @Environment(\.kOverlays) private var overlays

    var body: some View {
        KSettingRow(person.title, detail: detail) {
            if person.you { KChip(String(localized: "You"), kind: .accent) }
            KChip(person.person?.title ?? "")
            if team.canChange(person) {
                KMenuButton(entries: entries) { KIcon(.more, size: .sm) }
                    .accessibilityLabel(String(localized: "What to do with \(person.title)"))
                    .disabled(team.isBusy)
            }
        }
    }

    private var detail: String? {
        var parts: [String] = []
        if team.isAmbiguous(person), !person.name.isEmpty { parts.append(person.code) }
        if let before = person.knownAs { parts.append(String(localized: "Was called \(before) before.")) }
        return parts.isEmpty ? nil : parts.joined(separator: " ")
    }

    private func entries() -> [KMenuEntry] {
        var entries: [KMenuEntry] = team.mine.gives.map { role in
            .action(role.title, isChecked: person.person == role) {
                guard person.person != role else { return }
                if TeamModel.comparesBefore(role) {
                    overlays?.show(.compare(team, person, .admin), of: team.sync)
                } else {
                    Task { await team.setRole(role, of: person) }
                }
            }
        }
        entries.append(.divider)
        if team.mine == .owner {
            entries.append(.action(String(localized: "Pass the space on…"), icon: .forward) { overlays?.show(.compare(team, person, .passOn), of: team.sync) })
        }
        entries.append(.action(String(localized: "Take out…"), icon: .close, isDestructive: true, perform: confirmRemove))
        return entries
    }

    private func confirmRemove() {
        overlays?.confirmation = KConfirmation(
            title: String(localized: "Take \(person.title) out?"),
            message: String(localized: "They get nothing new from now on. They keep what they already have on their devices."),
            confirmTitle: String(localized: "Take out"), isDestructive: true
        ) { [team, person] in Task { await team.remove(person) } }
    }
}
