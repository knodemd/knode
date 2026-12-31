import KnodeCore
import SwiftUI

extension TeamPerson: @retroactive Identifiable { public var id: String { account } }
extension TeamInvite: @retroactive Identifiable {}

/// Who is in a space, who waits to come in, and the invitations nobody has used.
struct PeopleScreen: View {
    let space: SpaceRef
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var people: [TeamPerson]?
    @State private var invites: [TeamInvite] = []
    @State private var problem: SyncProblem?
    @State private var isInviting = false
    @State private var leaves = false
    @State private var deletes = false
    @State private var deletesAnyway = false
    @State private var typed = ""

    private var sync: SyncCenter { model.sync }
    private var mine: Role { people?.first(where: \.you)?.role.flatMap(Role.init) ?? sync.role(in: space.id) ?? .reader }

    var body: some View {
        KForm {
            if let people {
                let waiting = people.filter(\.waiting)
                if !waiting.isEmpty, mine.runsPeople {
                    Section {
                        ForEach(waiting) { person in row(person) }
                    } header: { Text("Waiting to be let in") } footer: { Group { Text("Knode could not check that they had your link, so you decide.") }.kMeta() }
                }
                Section {
                    ForEach(people.filter { !$0.waiting }.sorted(by: Self.order)) { person in row(person) }
                    if mine.runsPeople { Button { isInviting = true } label: { KLabel("Invite someone…", glyph: .add) }.accessibilityIdentifier("invite") }
                } header: { Text("In this space") }
                if !invites.isEmpty {
                    Section {
                        ForEach(invites) { invite in InviteRow(invite: invite, space: space, problem: $problem, done: load) }
                    } header: { Text("Invitations nobody has used") }
                }
                ways(people)
            } else if problem == nil {
                Section { ProgressView().frame(maxWidth: .infinity) }
            }
            if problem != nil {
                Section {
                    ProblemRow(problem: problem)
                    if problem?.losesSomething == true { Button("Delete it anyway…", role: .destructive) { deletesAnyway = true }.foregroundStyle(Color.kDanger) }
                    if people == nil { Button("Try again") { Task { await load() } }.font(KFont.text(.body, .semibold)) }
                }
            }
        }
        .navigationTitle("People")
        .navigationBarTitleDisplayMode(.inline)
        .task(id: sync.reports[space.id]?.peopleWaiting) { await load() }
        .refreshable { await sync.sync(space.id); await load() }
        .sheet(isPresented: $isInviting) {
            NavigationStack { InviteView(space: space) }.environment(model).knodeStyle().onDisappear { Task { await load() } }
        }
        .confirmationDialog("Leave “\(space.name)”?", isPresented: $leaves, titleVisibility: .visible) {
            Button("Leave", role: .destructive) { attempt { try await sync.leaveSpace(space.id); dismiss() } }
        } message: { Text("Your copy stays on this device and stops syncing. To come back you need another invitation.") }
        .alert("Delete “\(space.name)” from the server?", isPresented: $deletes) {
            TextField("Name of the space", text: $typed).textInputAutocapitalization(.never).autocorrectionDisabled()
            Button("Cancel", role: .cancel) {}
            Button("Delete for everyone", role: .destructive) { attempt { try await sync.deleteFromServer(space.id, typed: typed); dismiss() } }
        } message: { Text("It stops syncing for everyone, for good. Each person keeps the copy they have, without the files they never opened. Type its name to go on.") }
        .confirmationDialog("Delete it and lose what is not here?", isPresented: $deletesAnyway, titleVisibility: .visible) {
            Button("Delete for everyone", role: .destructive) { attempt { try await sync.deleteFromServer(space.id, typed: typed, anyway: true); dismiss() } }
        } message: { Text("What is only on the server is lost for good.") }
    }

    private func row(_ person: TeamPerson) -> some View {
        NavigationLink { PersonScreen(space: space, person: person, mine: mine, people: people ?? []) } label: {
            HStack {
                VStack(alignment: .leading, spacing: 3) {
                    PersonName(person: person)
                    // The names come from the server: two alike are told apart by their codes.
                    if person.name.isEmpty || (people ?? []).filter({ $0.name == person.name }).count > 1 { Text(verbatim: person.code).font(KFont.mono(.caption)).foregroundStyle(Color.kMuted) }
                }
                Spacer()
                Text(person.waiting ? String(localized: "Waiting") : person.role.flatMap(Role.init)?.title ?? "").kMeta()
            }
            .accessibilityElement(children: .combine)
        }
    }

    private static func order(_ one: TeamPerson, _ other: TeamPerson) -> Bool {
        func rank(_ person: TeamPerson) -> Int { person.role.flatMap(Role.init).flatMap(Role.allCases.firstIndex) ?? 9 }
        return (rank(one), one.name.lowercased()) < (rank(other), other.name.lowercased())
    }

    @ViewBuilder private func ways(_ people: [TeamPerson]) -> some View {
        let owners = people.filter { $0.role == Role.owner.rawValue && !$0.waiting }.count
        Section {
            if mine != .owner || owners > 1 { Button("Leave this space…", role: .destructive) { leaves = true }.foregroundStyle(Color.kDanger) }
            if mine == .owner { Button("Delete from the server…", role: .destructive) { typed = ""; deletes = true }.foregroundStyle(Color.kDanger) }
        } footer: {
                Group {
            if mine == .owner, owners == 1, people.count > 1 { Text("To leave, make someone else the owner first.") }
                }.kMeta()
            }
    }

    private func attempt(_ work: @escaping @MainActor () async throws -> Void) {
        problem = nil
        Task { do { try await work() } catch { problem = SyncProblem(error) } }
    }

    private func load() async {
        do {
            let found = try await sync.people(in: space.id)
            people = found
            let runs = found.first(where: \.you)?.role.flatMap(Role.init)?.runsPeople == true
            invites = runs ? (try? await sync.invites(to: space.id)) ?? invites : []
        } catch { problem = SyncProblem(error) }
    }
}

/// Someone by their name, or that it is not known yet.
struct PersonName: View {
    var person: TeamPerson

    var body: some View {
        if person.you { Text("\(person.name) (you)") } else if person.name.isEmpty { Text("Someone with no name yet") } else { Text(verbatim: person.name) }
    }
}

private struct InviteRow: View {
    var invite: TeamInvite
    var space: SpaceRef
    @Binding var problem: SyncProblem?
    var done: () async -> Void
    @Environment(AppModel.self) private var model

    var body: some View {
        HStack {
            VStack(alignment: .leading, spacing: 3) {
                Text(Role(rawValue: invite.role)?.title ?? invite.role)
                Text("Ends \(Date(timeIntervalSince1970: Double(invite.expiresAt)).formatted(.relative(presentation: .named)))").kMeta()
            }
            .accessibilityElement(children: .combine)
            Spacer()
            AsyncButton(problem: $problem) { try await model.sync.cancelInvite(invite.id, to: space.id); await done() } label: { Text("Cancel it").font(KFont.text(.subheadline, .semibold)) }
                .buttonStyle(.bordered)
        }
    }
}

/// One person: what they may do, and what this person may do about them.
struct PersonScreen: View {
    let space: SpaceRef
    let person: TeamPerson
    let mine: Role
    let people: [TeamPerson]
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var problem: SyncProblem?
    @State private var role: Role?
    @State private var comparing: Compared?
    @State private var removes = false
    @State private var refuses = false

    /// What waits until the person says that the codes are the same.
    enum Compared: Identifiable {
        case letIn(Role), admin, owner
        var id: String { switch self { case .letIn(let role): "in-\(role)"; case .admin: "admin"; case .owner: "owner" } }
    }

    private var sync: SyncCenter { model.sync }
    private var theirs: Role? { person.role.flatMap(Role.init) }

    var body: some View {
        KForm {
            Section {
                SyncHeading(
                    glyph: .profile, title: person.name.isEmpty ? Text("Someone with no name yet") : Text(verbatim: person.name),
                    message: person.waiting ? Text("Accepted an invitation and waits to be let in.") : Text(theirs?.explanation ?? "")
                )
                if let before = person.knownAs { Text("Was called \(before) before.").font(KFont.text(.subheadline)) }
            }
            Section { AccountCode(code: person.code).listRowInsets(EdgeInsets()) } header: { Text(person.you ? "Your code" : "Their code") } footer: {
                Group {
                person.you ? Text("Someone who lets you in a space may ask for it, to be sure that you are you. It is no secret.")
                    : Text("They see the same one in their Knode, in Settings > Sharing. If it is another, someone is taking their place.")
                }.kMeta()
            }
            if person.waiting, mine.runsPeople { waiting } else if !person.you, let theirs, mine.manages(theirs) { manage(theirs) }
            if problem != nil { Section { ProblemRow(problem: problem) } }
        }
        .navigationTitle(person.name)
        .navigationBarTitleDisplayMode(.inline)
        .onAppear { if role == nil, !person.waiting { role = theirs } }
        .sheet(item: $comparing) { what in
            CompareView(person: person) { try await confirm(what) }.knodeStyle()
        }
        .confirmationDialog("Take \(person.name) out?", isPresented: $removes, titleVisibility: .visible) {
            Button("Take out", role: .destructive) { attempt { try await sync.removePerson(person.account, from: space.id) } }
        } message: { Text("They keep the notes they already have. What is written from now on doesn't reach them.") }
        .confirmationDialog("Say no to \(person.name)?", isPresented: $refuses, titleVisibility: .visible) {
            Button("Don't let in", role: .destructive) { attempt { try await sync.refuse(person.account, in: space.id) } }
        } message: { Text("They get nothing, and see that you said no. Another invitation lets them try again.") }
    }

    private var waiting: some View {
        Section {
            // Never chosen for them: what their invitation says is only what the server tells.
            ForEach(mine.gives, id: \.self) { option in RoleRow(role: option, isChosen: role == option) { role = option } }
            Button("Let in…") { if let role { comparing = .letIn(role) } }.disabled(role == nil).font(KFont.text(.body, .semibold))
            Button("Don't let in…", role: .destructive) { refuses = true }.foregroundStyle(Color.kDanger)
        } header: { Text("What they may do") } footer: {
                Group {
            if let theirs { Text("The server says that they were invited to this role: \(theirs.title).") }
                    LinksOfOthersNote()
                }.kMeta()
            }
    }

    private func manage(_ theirs: Role) -> some View {
        Group {
            Section {
                ForEach(mine.gives, id: \.self) { option in
                    RoleRow(role: option, isChosen: role == option) {
                        guard option != role else { return }
                        if option == .admin { comparing = .admin } else { change(to: option) }
                    }
                }
            } header: { Text("What they may do") } footer: { LinksOfOthersNote() }
            Section {
                if mine == .owner { Button("Make \(person.name) the owner…") { comparing = .owner } }
                Button("Take out of the space…", role: .destructive) { removes = true }.foregroundStyle(Color.kDanger)
            } footer: { Group { if mine == .owner { Text("The new owner is not asked, and you stay as an admin.") } }.kMeta() }
        }
    }

    private func change(to wanted: Role) {
        let before = role
        role = wanted
        problem = nil
        Task { do { try await sync.setRole(wanted, of: person.account, in: space.id) } catch { role = before; problem = SyncProblem(error) } }
    }

    private func confirm(_ what: Compared) async throws {
        switch what {
        case .letIn(let role): try await sync.letIn(person.account, to: space.id, as: role); dismiss()
        case .admin: try await sync.setRole(.admin, of: person.account, in: space.id); role = .admin
        case .owner: try await sync.passOwnership(of: space.id, to: person.account); dismiss()
        }
    }

    private func attempt(_ work: @escaping @MainActor () async throws -> Void) {
        problem = nil
        Task { do { try await work(); dismiss() } catch { problem = SyncProblem(error) } }
    }
}

/// A role to choose, with what it means.
struct RoleRow: View {
    var role: Role
    var isChosen: Bool
    var choose: () -> Void

    var body: some View {
        Button(action: choose) {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(role.title)
                    Text(role.explanation).kMeta()
                }
                Spacer(minLength: 0)
                if isChosen { Glyph(.done, points: 17.5).foregroundStyle(Color.kBrand).accessibilityHidden(true) }
            }
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(isChosen ? .isSelected : [])
    }
}

/// The names come from the server and the code does not: compared before trusting someone more.
struct CompareView: View {
    let person: TeamPerson
    var confirm: @MainActor () async throws -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var problem: SyncProblem?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                Text("Is it really \(person.name.isEmpty ? String(localized: "them") : person.name)?").font(KFont.text(.title2, .semibold)).accessibilityAddTraits(.isHeader)
                if let before = person.knownAs { Text("Was called \(before) before.").font(KFont.text(.subheadline, .medium)) }
                AccountCode(code: person.code)
                Text("Ask them for the code they see in Knode, in Settings > Sharing, by phone or face to face. Is it the same?").foregroundStyle(Color.kMuted)
                ProblemRow(problem: problem)
            }
            .padding(28)
            .frame(maxWidth: 560)
            .frame(maxWidth: .infinity)
        }
        .scrollBounceBehavior(.basedOnSize)
        .background(Color.kBackground)
        .bottomButton {
            VStack(spacing: 8) {
                AsyncButton(problem: $problem) { try await confirm(); dismiss() } label: { Text("It is the same") }.buttonStyle(KPrimaryButtonStyle())
                Button("It is not, or I can't ask") { dismiss() }.frame(minHeight: 44)
            }
        }
        .presentationDetents([.medium, .large])
    }
}

/// Invites one person. A space that is on this device only, or in iCloud, says first what it takes.
struct InviteView: View {
    let space: SpaceRef
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var role = Role.editor
    @State private var days = 7
    @State var made: NewTeamInvite?
    @State private var copied = false
    @State private var problem: SyncProblem?
    @State private var addsServer = false

    private var sync: SyncCenter { model.sync }

    var body: some View {
        Group {
            if let made { link(made) } else if let carrier = sync.carrier(of: space.id) {
                if carrier.isServer { form } else { moving }
            } else { needsServer }
        }
        .navigationTitle("Invite someone")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar { ToolbarItem(placement: .cancellationAction) { Button(made == nil ? "Cancel" : "Close") { dismiss() } } }
        .sheet(isPresented: $addsServer) { ServerSetupView(space: space).environment(model).knodeStyle() }
    }

    private var form: some View {
        KForm {
            Section {
                ForEach((sync.role(in: space.id) ?? .reader).gives, id: \.self) { option in RoleRow(role: option, isChosen: role == option) { role = option } }
            } header: { Text("What they may do") } footer: { LinksOfOthersNote() }
            Section {
                Picker("The link works for", selection: $days) {
                    ForEach([1, 7, 30], id: \.self) { Text("\($0) days").tag($0) }
                }
            } footer: { Text("They will see everything in the space, also what was written before. With other software they could also recover notes erased for good.").kMeta() }
            if problem != nil { Section { ProblemRow(problem: problem) } }
        }
        .bottomButton {
            AsyncButton(problem: $problem) { made = try await sync.invite(to: space.id, as: role, days: days) } label: { Text("Make the link") }
                .buttonStyle(KPrimaryButtonStyle())
                .accessibilityIdentifier("make-link")
        }
    }

    private func link(_ made: NewTeamInvite) -> some View {
        KForm {
            Section {
                SyncHeading(glyph: .link, title: Text("Send this link to one person"), message: Text("It lets in one person, once. It is not shown again, so send it now."))
                Text(verbatim: made.link).font(KFont.mono(.footnote)).lineLimit(4).textSelection(.enabled).privacySensitive()
                Button { UIPasteboard.general.string = made.link; copied = true } label: { KLabel(copied ? "Copied" : "Copy the link", glyph: copied ? .done : .copy) }
                ShareLink(item: made.link) { KLabel("Share…", glyph: .export) }
            } footer: { Group { Text("They come in when this device, or the one of another owner or admin, is on. If you change your mind, cancel it in People.") }.kMeta() }
        }
    }

    private var needsServer: some View {
        KForm {
            Section {
                SyncHeading(glyph: .people, title: Text("People share a space through a Knode server"), message: Text("It is a computer that you or someone you trust runs. It carries the notes of “\(space.name)” between you, and can't read them."))
            }
            Section {
                ForEach(sync.servers) { server in
                    AsyncButton(problem: $problem) { try await sync.turnOn(space.id, through: server) } label: { Text("Use \(server.name)") }
                }
                Button { addsServer = true } label: { KLabel(sync.servers.isEmpty ? "Set up a server…" : "Use another server…", glyph: .add) }
            }
            if problem != nil { Section { ProblemRow(problem: problem) } }
        }
    }

    /// A space has one way to travel: it moves by hand.
    private var moving: some View {
        KForm {
            Section {
                SyncHeading(glyph: .people, title: Text("This space goes through your iCloud"), message: Text("iCloud is only for your own devices. To share “\(space.name)”, move it to a Knode server by hand:"))
                step(1, "On every device, wait until this space is up to date and its files are there.")
                step(2, "On every device, turn off iCloud for this space. Its notes stay.")
                step(3, "Here, turn it on through a server. Then do the same on the other devices.")
            }
        }
    }

    private func step(_ number: Int, _ text: LocalizedStringKey) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text(number, format: .number).font(KFont.text(.body, .semibold)).foregroundStyle(Color.kMuted)
            Text(text)
        }
        .accessibilityElement(children: .combine)
    }
}
