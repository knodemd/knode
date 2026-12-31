import KnodeCore
import SwiftUI

/// The first run, in three short screens: what Knode does, where the notes start, and the space.
struct WelcomeView: View {
    /// The screens after the first: where the notes start, and each way.
    enum Step: Hashable { case choice, new, mine, otherWays, invited }

    @Environment(AppModel.self) private var model
    @State private var name = ""
    @State var path: [Step] = []

    var body: some View {
        NavigationStack(path: $path) {
            WelcomeIntro(name: $name) { path = [.choice] }
                .navigationDestination(for: Step.self) { step in
                    switch step {
                    case .choice: WelcomeChoice()
                    case .new: FirstSpaceForm { await model.welcome(person: name, space: $0) }
                    case .mine:
                        ConnectScreen(app: model, otherWays: { path.append(.otherWays) }) { _ in await finish() }
                            .toolbar { ToolbarItem(placement: .topBarTrailing) { Button("Later") { Task { await finish() } } } }
                    case .otherWays: BringSpaceForm { await finish() }
                    case .invited:
                        OpenInvitationForm().bottomButton(givesWay: true) {
                            Button("Go to my notes") { Task { await finish() } }.buttonStyle(KPrimaryButtonStyle())
                        }
                    }
                }
        }
        .interactiveDismissDisabled()
        .onAppear { if name.isEmpty, model.library.settings.hasPerson { name = model.library.settings.person } }
        // The code of the Mac, read with the Camera before anything else.
        .onChange(of: model.pairing, initial: true) { if model.pairing != nil, path.last != .mine { path = [.choice, .mine] } }
    }

    /// Without a name here, the one they have on the other device stays.
    private func finish() async { await model.welcome(person: name.isEmpty && model.library.settings.hasPerson ? model.library.settings.person : name) }
}

private struct WelcomeIntro: View {
    @Binding var name: String
    let next: () -> Void
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 28) {
                Glyph(.knode, points: 56).foregroundStyle(Color.kBrand).accessibilityHidden(true)
                Text("One memory for you and your AI").font(KFont.text(.largeTitle, .semibold)).tracking(-0.6)
                    .accessibilityAddTraits(.isHeader)
                VStack(alignment: .leading, spacing: 22) {
                    WelcomePoint(.edit, "Write what matters", "Your notes, linked to each other and saved by themselves.")
                    WelcomePoint(.export, "Save from any app", "Share a page, a photo or a file with Knode and it lands in your space.")
                    WelcomePoint(.microphone, "Say it instead", "Record a thought or a meeting. It becomes text on this device.")
                    WelcomePoint(.connect, "Your AIs, from the Mac", "They connect in Knode for Mac. What you write here reaches them when your Mac has the same space.")
                }
                // In the largest text sizes they would cover what there is to read.
                if size.isAccessibilitySize { start }
            }
            .padding(28)
            .padding(.top, 20)
            .frame(maxWidth: 560)
            .frame(maxWidth: .infinity)
        }
        .scrollBounceBehavior(.basedOnSize)
        .background(Color.kBackground)
        .toolbarVisibility(.hidden, for: .navigationBar)
        // With the button, so that a small screen shows it too.
        .bottomButton { if !size.isAccessibilitySize { start } }
    }

    private var start: some View {
        VStack(spacing: 12) {
            TextField("Your name", text: $name)
                .textContentType(.givenName).submitLabel(.done)
                .padding(.horizontal, 16).frame(minHeight: 52)
                .background(Color.kPanel, in: .rect(cornerRadius: 12))
                .overlay { RoundedRectangle(cornerRadius: 12).stroke(Color.kLine) }
            Button("Continue", action: next)
                .buttonStyle(KPrimaryButtonStyle())
                .accessibilityIdentifier("continue")
        }
    }
}

struct WelcomeChoice: View {
    var body: some View {
        KForm {
            Section {
                SyncHeading(glyph: .home, title: Text("Where do your notes start?"), message: Text("Knode keeps notes in spaces. You can have several, such as one for home and one for work, and each is kept apart."))
            }
            Section {
                choice(.new, .add, "Start a new space", "If you are new to Knode. It is on this device, and you can take it to others later.")
                    .accessibilityIdentifier("new-space")
                choice(.mine, .connect, "Bring mine from my Mac", "Scan a code on your Mac, and they come by themselves.")
                    .accessibilityIdentifier("bring-space")
                choice(.invited, .people, "Someone invited me", "If they sent you a link to a space of theirs.")
                    .accessibilityIdentifier("invited")
            }
        }
        .navigationBarTitleDisplayMode(.inline)
    }

    private func choice(_ step: WelcomeView.Step, _ glyph: KGlyph, _ title: LocalizedStringKey, _ text: LocalizedStringKey) -> some View {
        NavigationLink(value: step) { WelcomePoint(glyph, title, text).padding(.vertical, 6) }
    }
}

/// The first space: only its name, which can be changed later.
struct FirstSpaceForm: View {
    let start: @MainActor (String) async -> Void
    @Environment(AppModel.self) private var model
    @State private var name = ""
    @State private var isWorking = false

    var body: some View {
        KForm {
            Section {
                SyncHeading(glyph: .home, title: Text("Name your space"), message: Text("You can change it later, and make more spaces."))
                TextField("Name", text: $name).submitLabel(.done).accessibilityIdentifier("space-name")
            }
        }
        .navigationBarTitleDisplayMode(.inline)
        .bottomButton {
            Button("Start") {
                isWorking = true
                Task {
                    await start(name)
                    // Still here: it could not be made, and they may try again.
                    isWorking = false
                }
            }
            .buttonStyle(KPrimaryButtonStyle())
            .disabled(isWorking || name.trimmingCharacters(in: .whitespaces).isEmpty)
            .accessibilityIdentifier("start")
        }
        .onAppear { if name.isEmpty { name = model.space.name } }
    }
}

/// Bringing a space of another device: what to do there, and what has arrived.
struct BringSpaceForm: View {
    let done: @MainActor () async -> Void
    @Environment(AppModel.self) private var model
    @State private var problem: SyncProblem?
    @State private var isLooking = false
    @State private var addsServer = false

    private var sync: SyncCenter { model.sync }

    var body: some View {
        KForm {
            Section {
                SyncHeading(glyph: .cloud, title: Text("Bring your space here"), message: explanation)
                if sync.hasICloud {
                    AsyncButton(problem: $problem) { await look() } label: { Text("Look again").font(KFont.text(.body, .semibold)) }.disabled(isLooking)
                }
            }
            OffersSection(isLooking: isLooking, problem: $problem)
            Section {
                Button { addsServer = true } label: { KLabel("My notes are on a Knode server…", glyph: .home) }
            } footer: { Group { Text("You need its address and your recovery phrase, the 24 words Knode gave you on the other device.") }.kMeta() }
        }
        .navigationBarTitleDisplayMode(.inline)
        .sheet(isPresented: $addsServer) { ServerSetupView(isBack: true).environment(model).knodeStyle() }
        .bottomButton {
            Button(hasBrought ? "Go to my notes" : "I'll do it later") { Task { await done() } }.buttonStyle(KPrimaryButtonStyle())
        }
        .task { await look() }
    }

    private var hasBrought: Bool { model.spaces.contains { sync.carrier(of: $0.id) != nil } }

    private var explanation: Text {
        sync.hasICloud
            ? Text("On the Mac, turn on iCloud for the space, in Settings > Devices > Advanced. This device needs the same Apple Account. The space then shows here.")
            : Text("iCloud is not in this version of Knode. A Knode server does the same.")
    }

    /// Their other device left what opens the space in iCloud: there is nothing to type.
    private func look() async {
        guard sync.hasICloud, !isLooking else { return }
        isLooking = true
        problem = nil
        do {
            if sync.canJoinICloud { try await sync.setUpICloud() }
            await sync.becomeActive()
        } catch { problem = SyncProblem(error) }
        isLooking = false
    }
}

/// An icon, a few words and what they mean.
struct WelcomePoint: View {
    var glyph: KGlyph
    var title: LocalizedStringKey
    var text: LocalizedStringKey

    init(_ glyph: KGlyph, _ title: LocalizedStringKey, _ text: LocalizedStringKey) {
        self.glyph = glyph
        self.title = title
        self.text = text
    }

    var body: some View {
        HStack(alignment: .top, spacing: 16) {
            Glyph(glyph, points: 24.5).foregroundStyle(Color.kBrand).frame(minWidth: 28).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(title).font(KFont.text(.body, .semibold))
                Text(text).font(KFont.text(.subheadline)).foregroundStyle(Color.kMuted)
            }
        }
        .accessibilityElement(children: .combine)
    }
}
