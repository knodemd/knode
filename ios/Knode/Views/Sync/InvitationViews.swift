import KnodeCore
import SwiftUI

/// Opening an invitation, as a sheet of its own.
struct OpenInvitationView: View {
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            OpenInvitationForm().toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } } }
        }
    }
}

/// The link of an invitation: who invites and to what, and accepting it.
struct OpenInvitationForm: View {
    @Environment(AppModel.self) private var model
    @State private var link = ""
    @State var invitation: SyncCenter.Invitation?
    @State private var name = ""
    @State private var problem: SyncProblem?
    @State var isAccepted = false
    @State private var showsPhrase = false

    private var sync: SyncCenter { model.sync }

    var body: some View {
        KForm {
            if isAccepted { accepted } else if let invitation { found(invitation) } else { paste }
            if problem != nil { Section { ProblemRow(problem: problem?.whileSettingUp) } }
        }
        .navigationTitle("Invitation")
        .navigationBarTitleDisplayMode(.inline)
        .sheet(isPresented: $showsPhrase) {
            NavigationStack { PhraseForm(isFirst: true) { showsPhrase = false } }.environment(model).knodeStyle().interactiveDismissDisabled()
        }
        .onAppear { if name.isEmpty, model.library.settings.hasPerson { name = model.library.settings.person } }
        .onDisappear { sync.forgetAcceptProblem() }
    }

    private var paste: some View {
        Section {
            SyncHeading(glyph: .people, title: Text("Come in to a space of someone else"), message: Text("Paste the whole link they sent you. Nothing happens until you accept."))
            HStack {
                TextField("https://…", text: $link)
                    .keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                    .accessibilityLabel("Link of the invitation").accessibilityIdentifier("invitation-link").privacySensitive()
                    .submitLabel(.go).onSubmit(look)
                PasteButton(payloadType: String.self) { found in Task { @MainActor in link = found.first ?? ""; look() } }.labelStyle(.iconOnly).buttonBorderShape(.capsule)
            }
            Button("Open", action: look).font(KFont.text(.body, .semibold)).disabled(link.trimmingCharacters(in: .whitespaces).isEmpty)
        }
    }

    @ViewBuilder private func found(_ invitation: SyncCenter.Invitation) -> some View {
        switch invitation {
        case .newServer(let server, _):
            Section {
                SyncHeading(glyph: .home, title: Text(verbatim: server), message: Text("The invitation is on this server, and you don't use it yet. Accepting opens an account there for you. The server carries notes and can't read them. Go on only if you trust who sent you the link."))
            }
            Section {
                TextField("Your name", text: $name).textContentType(.name).accessibilityIdentifier("invitation-name")
            } header: { Text("Your name") } footer: { Group { Text("The people in the space see it.") }.kMeta() }
        case .known(let invited):
            Section {
                SyncHeading(
                    glyph: .people, title: invited.name.isEmpty ? Text("Someone invites you to a space") : Text("\(invited.name) invites you to a space"),
                    message: Text(Role(rawValue: invited.role)?.explanation ?? "")
                )
                LabeledContent("Your role", value: Role(rawValue: invited.role)?.title ?? invited.role)
                LabeledContent("Ends", value: Date(timeIntervalSince1970: Double(invited.expiresAt)).formatted(.relative(presentation: .named)))
            } footer: { Group { Text("You see the name of the space once you are in.") }.kMeta() }
        }
        Section {
            AsyncButton(problem: $problem) {
                let isNew = try await sync.accept(link, name: name)
                isAccepted = sync.acceptProblem == nil
                problem = sync.acceptProblem
                // The link did its work: nothing keeps it.
                link = ""
                self.invitation = nil
                if isNew { showsPhrase = true }
            } label: { Text("Accept").font(KFont.text(.body, .semibold)) }
                .disabled(needsName && name.trimmingCharacters(in: .whitespaces).isEmpty)
                .accessibilityIdentifier("accept")
            Button("Not now", role: .cancel) { self.invitation = nil; link = ""; problem = nil }
        }
    }

    private var needsName: Bool { if case .newServer = invitation { true } else { false } }

    private var accepted: some View {
        Section {
            SyncHeading(glyph: .done, title: Text("Accepted. Now they let you in"), message: Text("It happens by itself when a device of an owner or an admin is on. The space then shows in Settings > Sharing, to bring it here."))
            if let code = sync.myCode {
                VStack(alignment: .leading, spacing: 10) {
                    Text("If they ask for your code, it is this one:").font(KFont.text(.subheadline))
                    AccountCode(code: code)
                }
                .padding(.vertical, 6)
            }
        }
    }

    private func look() {
        problem = nil
        Task { do { invitation = try await sync.look(at: link) } catch { problem = SyncProblem(error) } }
    }
}
