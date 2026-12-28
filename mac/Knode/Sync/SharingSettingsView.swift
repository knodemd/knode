import SwiftUI

/// Settings > Sharing.
struct SharingSettingsView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if let sync = model.sync {
            SharingPane(sync: sync, spaces: model.sidebarSpaces.filter { !$0.isExample && !$0.isMissing }) { url in
                Task { await model.selectSpace(at: url) }
            }
            .task { await sync.watchDetails() }
            .task { await model.devices?.checkHost() }
        }
    }
}

/// The people of the spaces, the invitations and the links anyone can open.
struct SharingPane: View {
    let sync: SyncModel
    let spaces: [SpaceItem]
    /// Opens a space in the main window.
    var open: (URL) -> Void = { _ in }
    @State private var link = ""
    @State private var chosen: URL?
    @Environment(\.kOverlays) private var overlays

    private var ofOthers: [CarriedSpace] { sync.elsewhere.filter(\.isOfOthers) }
    /// The spaces that can have people: those on a server.
    private var shared: [SpaceItem] { spaces.filter { sync.server(for: $0.url) != nil && sync.entry(for: $0.url)?.isGone != true } }

    var body: some View {
        KSettingsPane {
            if sync.state == .serviceStopped {
                ServiceStoppedNotice()
            } else if sync.state == .loading {
                HStack(spacing: KSpace.x2) { KSpinner(); KExplanation(String(localized: "Loading what you share")) }
            } else {
                if let error = sync.errorMessage { KErrorText(error) }
                LinksLeftNotice(sync: sync)
                if !ofOthers.isEmpty { waiting }
                people
                invitation
                if !sync.servers.isEmpty { SyncPersonSection(sync: sync) }
                links
            }
        }
    }

    private var waiting: some View {
        KSettingsSection(String(localized: "Shared with you"), highlighted: ofOthers.contains(where: \.canBring)) {
            ForEach(Array(ofOthers.enumerated()), id: \.element.id) { index, space in
                if index > 0 { KHairline() }
                CarriedSpaceRow(sync: sync, space: space, open: open)
            }
        }
    }

    @ViewBuilder private var people: some View {
        let space = shared.first { $0.url == chosen } ?? shared.first
        KSettingsSection(String(localized: "Shared spaces")) {
            if let space {
                KSettingRow(String(localized: "People of"), detail: String(localized: "Choose a space to see who is in it and to invite someone.")) {
                    KDropdown(selection: Binding(get: { space.url }, set: { chosen = $0 }), options: shared.map { item in
                        KOption(item.url, item.icon.map { "\($0) \(item.name)" } ?? item.name)
                    }, size: .small)
                    .frame(width: 210)
                }
            } else {
                KExplanation(String(localized: "No space of this Mac can have people yet. Open Sync and People from the menu of a space to share it."))
            }
            if sync.hosting?.isHost == true {
                KHairline()
                KExplanation(String(localized: "Your spaces meet on this Mac, so only who is in your Tailscale network can come in or open a link. To share with others, use a server they can reach."))
            }
        }
        if let space { PeopleForm(sync: sync, space: space.url, name: space.name).id(space.url) }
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
            if sync.sharedNotes.isEmpty { KExplanation(String(localized: "You have no links now. You make one from the menu of a note or a space.")) }
            ForEach(sync.sharedNotes) { note in
                KHairline()
                SharedNoteRow(sync: sync, note: note)
            }
            if !sync.sharedNotes.isEmpty { ErasedEndsLinksNote() }
        }
    }
}

/// The code of the person and their name, as the others see them. Only with a server.
private struct SyncPersonSection: View {
    let sync: SyncModel
    @State private var typed: [String: String] = [:]

    var body: some View {
        KSettingsSection(String(localized: "You")) {
            if let code = sync.status.code {
                KSettingRow(String(localized: "Your code"), detail: String(localized: "When someone lets you into a space, they may ask for it to be sure it is you.")) {
                    CompareCode(code: code, size: 13)
                    CopyButton(text: code)
                }
            }
            ForEach(Array(sync.servers.enumerated()), id: \.element.id) { index, server in
                let name = Binding(get: { typed[server.id] ?? sync.names[server.id] ?? "" }, set: { typed[server.id] = $0 })
                if index > 0 || sync.status.code != nil { KHairline() }
                KSettingRow(String(localized: "Your name"), detail: String(localized: "What people see on \(sync.placeName(of: server)).")) {
                    KTextField(String(localized: "Name"), text: name, size: .small) { save(name.wrappedValue, in: server) }.frame(width: 170)
                    KButton(String(localized: "Save"), size: .small) { save(name.wrappedValue, in: server) }
                        .disabled(sync.isBusy || typed[server.id] == nil || typed[server.id] == sync.names[server.id])
                }
            }
        }
    }

    private func save(_ name: String, in server: SyncCarrier) {
        Task {
            await sync.rename(to: name, in: server.id)
            if sync.errorMessage == nil { typed[server.id] = nil }
        }
    }
}

/// After a server was taken off: the links that go on without this Mac.
struct LinksLeftNotice: View {
    let sync: SyncModel

    var body: some View {
        if sync.linksLeft > 0 {
            KBanner(.warning, title: String(localized: "\(sync.linksLeft) links go on working"),
                    message: String(localized: "They can't be ended from this Mac any more. Use the same server again with your recovery phrase to see them."), actionsBelow: false) {
                KButton(String(localized: "Done"), size: .small) { sync.linksLeft = 0 }
            }
        }
    }
}
