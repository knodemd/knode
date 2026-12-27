import KnodeCore
import SwiftUI

/// Sync and people, as a sheet of its own.
struct SyncView: View {
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            SyncScreen().toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
    }
}

/// A screen about the open space, as a sheet of its own.
struct SpaceSheet<Content: View>: View {
    @ViewBuilder var content: Content
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            content.toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
    }
}

/// Every space and how it stands, what there is on the person's other devices, and the ways notes
/// travel.
struct SyncScreen: View {
    @Environment(AppModel.self) private var model
    @State private var problem: SyncProblem?
    @State private var addsServer = false
    @State private var showsPhrase = false
    @State private var isLooking = false
    @State private var forgets = false

    private var sync: SyncCenter { model.sync }

    var body: some View {
        KForm {
            if !sync.isOn {
                Section {
                    SyncHeading(
                        glyph: .cloud, title: Text("Your notes on all your devices"),
                        message: Text("A space stays on this device until you choose it below. What leaves is encrypted here first: only you, and the people you invite, can read it.")
                    )
                }
            }
            if sync.phraseUnseen { unseenPhrase }
            if sync.keepsPhrase { keptPhrase }
            ForEach(sync.carriers.filter { sync.problems[$0.id].map { !$0.isOffline } ?? false }) { carrier in
                Section {
                    ProblemRow(problem: sync.problems[carrier.id], comesIntoView: false)
                    NavigationLink("What to do") { CarrierScreen(carrier: carrier) }
                } header: { Text(carrier.name) }
            }
            if sync.iCloudAsks, let carrier = sync.iCloud {
                Section {
                    ProblemRow(problem: sync.mirrorProblem, comesIntoView: false)
                    NavigationLink("What to do") { CarrierScreen(carrier: carrier) }
                } header: { Text("iCloud") }
            }
            OffersSection(isLooking: isLooking, problem: $problem)
            Section {
                ForEach(model.spaces) { space in
                    NavigationLink { SpaceSyncScreen(space: space) } label: { SpaceSyncRow(space: space) }
                }
            } header: { Text("Spaces on this device") }
            Section {
                NavigationLink { OpenInvitationForm() } label: { KLabel("Open an invitation", glyph: .people) }
            } footer: { Group { Text("Someone sent you a link to a space of theirs.") }.kMeta() }
            ways
        }
        .navigationTitle("Sync and people")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await sync.becomeActive() }
        .sheet(isPresented: $addsServer) { ServerSetupView().environment(model).knodeStyle() }
        .sheet(isPresented: $showsPhrase) { PhraseView().environment(model).knodeStyle() }
        .task {
            guard sync.canJoinICloud else { return }
            // Their other device left the phrase: nothing to type, and nothing of this one is sent.
            isLooking = true
            do { try await sync.setUpICloud() } catch { problem = SyncProblem(error) }
            isLooking = false
        }
    }

    /// Nothing syncs any more, and the words that opened everything are still here.
    private var keptPhrase: some View {
        Section {
            Button { showsPhrase = true } label: { KLabel("See your recovery phrase", glyph: .key) }
            Button("Forget it on this device…", role: .destructive) { forgets = true }.foregroundStyle(Color.kDanger)
        } footer: { Group { Text("This device keeps it, to sync again whenever you want.") }.kMeta() }
        .confirmationDialog("Forget your recovery phrase?", isPresented: $forgets, titleVisibility: .visible) {
            Button("Forget it", role: .destructive) { sync.forgetKeptPhrase() }
        } message: { Text("Without it, nobody can open what you left on a server. Keep the 24 words somewhere else first.") }
    }

    private var unseenPhrase: some View {
        Section {
            Button { showsPhrase = true } label: { KLabel("Keep your recovery phrase", glyph: .key) }
        } footer: { Group { Text("You have not kept it yet. Without it, nobody can open your notes if you lose your devices.") }.kMeta() }
    }

    private var ways: some View {
        Section {
            if let carrier = sync.iCloud {
                NavigationLink { CarrierScreen(carrier: carrier) } label: { KLabel("iCloud", glyph: .cloud) }
            } else if !sync.hasICloud {
                LabeledContent { Text("Not in this version").foregroundStyle(Color.kMuted) } label: { KLabel("iCloud", glyph: .cloud) }
            }
            ForEach(sync.servers) { carrier in
                NavigationLink { CarrierScreen(carrier: carrier) } label: {
                    Label { Text(verbatim: carrier.name) } icon: { Glyph(.home) }
                }
            }
            Button { addsServer = true } label: { KLabel("Use a Knode server…", glyph: .add) }
            if sync.isOn, !sync.phraseUnseen {
                Button { showsPhrase = true } label: { KLabel("See your recovery phrase", glyph: .key) }
            }
        } header: { Text("How notes travel") } footer: {
                Group {
            Text("iCloud is for your own devices. A Knode server is a computer that you or someone you trust runs, and it is the way to share a space with other people.")
                }.kMeta()
            }
    }
}

/// The spaces of the person's other devices and of other people, to bring here.
struct OffersSection: View {
    @Environment(AppModel.self) private var model
    var isLooking: Bool
    @Binding var problem: SyncProblem?

    var body: some View {
        let sync = model.sync
        if isLooking || !sync.offers.isEmpty || problem != nil {
            Section {
                if isLooking {
                    HStack(spacing: 12) { ProgressView(); Text("Looking for the spaces of your other devices…").foregroundStyle(Color.kMuted) }
                }
                ForEach(sync.offers) { offer in OfferRow(offer: offer, problem: $problem) }
                ProblemRow(problem: problem)
            } header: { Text("On your other devices") } footer: {
                Group {
                if sync.offers.contains(where: \.space.waiting), let code = sync.myCode {
                    Text("You come in when a device of an owner or an admin is on. If they ask for your code, it is \(code).")
                }
                }.kMeta()
            }
        }
    }
}

private struct SpaceSyncRow: View {
    @Environment(AppModel.self) private var model
    var space: SpaceRef

    var body: some View {
        let status = model.sync.status(of: space.id)
        HStack(spacing: 12) {
            SpaceIconView(icon: space.icon)
            VStack(alignment: .leading, spacing: 3) {
                Text(space.name)
                Text(status.title).kMeta()
            }
            Spacer(minLength: 0)
            SyncSign(status: status).accessibilityHidden(true)
        }
        .accessibilityElement(children: .combine)
    }
}

/// A space the person has elsewhere: to bring here, waiting, or where they were told no.
private struct OfferRow: View {
    @Environment(AppModel.self) private var model
    var offer: SyncCenter.Offer
    @Binding var problem: SyncProblem?

    var body: some View {
        if offer.space.refused {
            row(Text("An invitation"), Text("They said no. Another invitation lets you try again."))
        } else if offer.space.waiting {
            row(Text("An invitation"), Text("Waiting for someone to let you in"))
        } else {
            HStack {
                row(Text(verbatim: offer.space.name), Role(rawValue: offer.space.role) == .owner ? Text(verbatim: offer.carrier.name) : Text(Role(rawValue: offer.space.role)?.title ?? ""))
                Spacer()
                AsyncButton(problem: $problem) {
                    let id = try await model.sync.bring(offer)
                    model.reloadSpaces()
                    if let space = model.spaces.first(where: { $0.id == id }) { model.toast = Toast(message: "“\(space.name)” is on this device now") }
                } label: { Text("Bring here").font(KFont.text(.subheadline, .semibold)) }
                    .buttonStyle(.bordered)
                    .accessibilityLabel("Bring “\(offer.space.name)” here")
            }
        }
    }

    private func row(_ title: Text, _ detail: Text) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            title
            detail.kMeta()
        }
        .accessibilityElement(children: .combine)
    }
}

/// What the person has to know about the space they are looking at, at the top of its notes.
struct SpaceNotice: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let id = model.space.id
        let status = model.sync.status(of: id)
        if case .over(let deleted) = status {
            notice(.warning, deleted ? "An owner deleted this space on the server" : "You are not in this space any more",
                   "Your copy stays here, and it is yours to change. It doesn't sync any more.") {
                Button("Keep my copy") { model.sync.forget(id) }
            }
        } else if model.sync.saysReadOnly(id) {
            notice(.show, "You can only read this space", "What others write reaches you. To write in it too, ask someone who owns it.") {
                Button("OK") { model.sync.readOnlySaid(id) }
            }
        } else if case .needsAttention = status {
            notice(.warning, "Sync needs you", "Your notes are safe on this device.") {
                Button("See why") { model.sheet = .space }
            }
        } else if let waiting = model.sync.reports[id]?.peopleWaiting, waiting > 0, model.sync.role(in: id)?.runsPeople == true {
            notice(.people, "Someone waits to be let in", "They accepted an invitation to this space.") {
                Button("See who") { model.sheet = .people }
            }
        }
    }

    private func notice(_ glyph: KGlyph, _ title: LocalizedStringKey, _ text: LocalizedStringKey, @ViewBuilder action: () -> some View) -> some View {
        HStack(alignment: .top, spacing: 14) {
            Glyph(glyph, points: 17.5).foregroundStyle(Color.kBrand).padding(.top, 2).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(title).font(KFont.text(.subheadline, .semibold))
                Text(text).font(KFont.text(.subheadline)).foregroundStyle(Color.kMuted)
                action().font(KFont.text(.subheadline, .semibold)).buttonStyle(.borderless).frame(minHeight: 32)
            }
            Spacer(minLength: 0)
        }
        .padding(16)
        .background(Color.kPanel, in: .rect(cornerRadius: 12))
        .overlay { RoundedRectangle(cornerRadius: 12).stroke(Color.kLine) }
        .accessibilityElement(children: .contain)
    }
}
