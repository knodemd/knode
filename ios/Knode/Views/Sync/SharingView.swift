import KnodeCore
import SwiftUI

/// The spaces and the other people in them, invitations, and the links anyone can open.
struct SharingScreen: View {
    @Environment(AppModel.self) private var model
    @State private var problem: SyncProblem?
    @State private var inviting: SpaceRef?

    private var sync: SyncCenter { model.sync }

    var body: some View {
        KForm {
            Section {
                ForEach(model.spaces) { space in
                    if sync.isShared(space.id), !isOver(space) {
                        NavigationLink { PeopleScreen(space: space) } label: { row(space, waiting: waiting(in: space)) }
                    } else {
                        Button { inviting = space } label: { row(space, waiting: 0) }.buttonStyle(.plain).accessibilityHint("Invites someone")
                    }
                }
            } header: { Text("Who is in each space") } footer: { Group { Text("Choose a space to see its people or invite someone.") }.kMeta() }
            OffersSection(isOfOthers: true, problem: $problem)
            Section {
                NavigationLink { OpenInvitationForm() } label: { KLabel("Open an invitation", glyph: .people) }
            } footer: { Group { Text("Someone sent you a link to a space of theirs.") }.kMeta() }
            if !sync.servers.isEmpty {
                Section {
                    ForEach(sync.servers) { carrier in
                        NavigationLink { NoteLinksScreen(carrier: carrier) } label: {
                            VStack(alignment: .leading, spacing: 3) {
                                KLabel("Links anyone can open", glyph: .link)
                                if sync.servers.count > 1 { Text(verbatim: carrier.name).kMeta() }
                            }
                        }
                    }
                } footer: { Group { Text("Notes and spaces that anyone with their link can read.") }.kMeta() }
            }
            if !sync.servers.isEmpty, let code = sync.myCode {
                Section { AccountCode(code: code).listRowInsets(EdgeInsets()) } header: { Text("Your code") } footer: {
                    Group { Text("Someone who lets you in a space may ask for it, to be sure that you are you. It is no secret.") }.kMeta()
                }
            }
        }
        .navigationTitle("Sharing")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await sync.becomeActive() }
        .sheet(item: $inviting) { space in NavigationStack { InviteView(space: space) }.environment(model).knodeStyle() }
    }

    private func isOver(_ space: SpaceRef) -> Bool { if case .over = sync.status(of: space.id) { true } else { false } }

    private func waiting(in space: SpaceRef) -> Int {
        sync.role(in: space.id)?.runsPeople == true ? Int(sync.reports[space.id]?.peopleWaiting ?? 0) : 0
    }

    private func row(_ space: SpaceRef, waiting: Int) -> some View {
        HStack(spacing: 12) {
            SpaceIconView(icon: space.icon)
            Text(space.name)
            Spacer(minLength: 0)
            if waiting > 0 { Text("\(waiting) waiting").kMeta() } else if !sync.isShared(space.id) { Text("Only you").kMeta() }
        }
        .contentShape(.rect)
        .accessibilityElement(children: .combine)
    }
}
