import KnodeCore
import SwiftUI

/// What turning iCloud on means, said once, with one button.
struct ICloudIntro: View {
    /// The space that starts syncing.
    let space: SpaceRef
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var problem: SyncProblem?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) {
                Glyph(.cloud, points: 42).foregroundStyle(Color.kBrand).accessibilityHidden(true)
                Text("“\(space.name)” on all your devices").font(KFont.text(.title, .semibold)).tracking(-0.4).accessibilityAddTraits(.isHeader)
                point(.note, "Its notes and files go to your iCloud", "They come down on each device where you turn this space on. Your other spaces stay where they are.")
                point(.`private`, "Apple can't read them", "They are encrypted on this device before they leave it.")
                point(.key, "Your recovery phrase opens them", "It is 24 words, kept in your iCloud Keychain so your next device types nothing. Keep them somewhere else too if you could lose every device. You find them in Sync and people.")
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
                AsyncButton(problem: $problem) {
                    try await model.sync.setUpICloud()
                    if let carrier = model.sync.iCloud { try await model.sync.turnOn(space.id, through: carrier) }
                    dismiss()
                } label: { Text("Turn on") }
                    .buttonStyle(KPrimaryButtonStyle())
                Button("Not now") { dismiss() }.frame(minHeight: 44)
            }
        }
    }

    private func point(_ glyph: KGlyph, _ title: LocalizedStringKey, _ text: LocalizedStringKey) -> some View {
        HStack(alignment: .top, spacing: 16) {
            Glyph(glyph, points: 21).foregroundStyle(Color.kBrand).frame(width: 28).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(title).font(KFont.text(.body, .semibold))
                Text(text).font(KFont.text(.subheadline)).foregroundStyle(Color.kMuted)
            }
        }
        .accessibilityElement(children: .combine)
    }
}

/// Starts using a server. For a space, it goes through it at once.
struct ServerSetupView: View {
    var space: SpaceRef?
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var address = ""
    @State private var name = ""
    @State private var code = ""
    @State private var phrase = ""
    @State var isBack = false
    @State private var problem: SyncProblem?
    @State private var showsPhrase = false

    private var hasPhrase: Bool { model.sync.phrase != nil }
    private var isReady: Bool {
        !address.trimmingCharacters(in: .whitespaces).isEmpty
            && (isBack ? !phrase.trimmingCharacters(in: .whitespaces).isEmpty : !name.trimmingCharacters(in: .whitespaces).isEmpty)
    }

    var body: some View {
        NavigationStack {
            Group {
                if showsPhrase { PhraseForm(isFirst: true) { dismiss() } } else { form }
            }
            .navigationBarTitleDisplayMode(.inline)
        }
        .interactiveDismissDisabled(showsPhrase)
    }

    private var form: some View {
        KForm {
            Section {
                TextField("notes.example.com", text: $address)
                    .textContentType(.URL).keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                    .accessibilityLabel("Address of the server")
                    .accessibilityIdentifier("server-address")
            } header: { Text("Address of the server") } footer: {
                Group {
                Text("A Knode server is a computer that you or someone you trust runs. It carries your notes between devices and people, and can't read them.")
                }.kMeta()
            }
            if !hasPhrase {
                Section {
                    Picker("Who you are there", selection: $isBack) {
                        Text("I'm new").tag(false)
                        Text("I use Knode elsewhere").tag(true)
                    }
                    .pickerStyle(.segmented)
                }
            }
            if isBack, !hasPhrase {
                Section {
                    TextField("24 words", text: $phrase, axis: .vertical).lineLimit(3...6)
                        .textInputAutocapitalization(.never).autocorrectionDisabled()
                        .accessibilityLabel("Your recovery phrase")
                } header: { Text("Your recovery phrase") } footer: { Group { Text("On your other device: Sync and people, then See your recovery phrase.") }.kMeta() }
            } else {
                Section {
                    TextField("Your name", text: $name).textContentType(.name).accessibilityIdentifier("server-name")
                } footer: { Group { Text("The people you share a space with see it.") }.kMeta() }
                Section {
                    TextField("Code (optional)", text: $code).textInputAutocapitalization(.never).autocorrectionDisabled()
                } footer: { Group { Text("Some servers ask for one. Whoever runs the server has it.") }.kMeta() }
            }
            if problem != nil { Section { ProblemRow(problem: problem?.whileSettingUp) } }
        }
        .navigationTitle("Knode server")
        .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        .bottomButton {
            AsyncButton(problem: $problem) {
                let sync = model.sync
                let isNew = try await sync.setUpServer(address, name: name, code: code, typed: isBack && !hasPhrase ? phrase : nil)
                if let space, let carrier = sync.servers.last { try await sync.turnOn(space.id, through: carrier) }
                if isNew { showsPhrase = true } else { dismiss() }
            } label: { Text("Connect") }
                .buttonStyle(KPrimaryButtonStyle())
                .disabled(!isReady)
        }
        .onAppear { if name.isEmpty, model.library.settings.hasPerson { name = model.library.settings.person } }
    }
}

/// The recovery phrase, to keep it, as a sheet.
struct PhraseView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            PhraseForm(isFirst: model.sync.phraseUnseen) { dismiss() }
                .navigationBarTitleDisplayMode(.inline)
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } } }
        }
    }
}

/// The 24 words. The first time, the person says that they kept them.
struct PhraseForm: View {
    var isFirst: Bool
    var done: () -> Void
    @Environment(AppModel.self) private var model
    @State private var isShown = false
    @State private var copied = false
    /// Whether the last word was on screen.
    @State private var sawAll = false
    @State private var words: [String] = []

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                Text("Your recovery phrase").font(KFont.text(.title, .semibold)).tracking(-0.4).accessibilityAddTraits(.isHeader)
                Text("These 24 words open your notes on a new device. Nobody can give them to you again: not Knode, and not whoever runs a server. Keep them where you keep important papers or in your password manager.")
                    .font(KFont.text(.subheadline)).foregroundStyle(Color.kMuted)
                if isShown || isFirst {
                    LazyVGrid(columns: [GridItem(.adaptive(minimum: 140), alignment: .leading)], alignment: .leading, spacing: 10) {
                        ForEach(Array(words.enumerated()), id: \.offset) { index, word in
                            HStack(spacing: 8) {
                                Text(index + 1, format: .number).kMeta().frame(minWidth: 22, alignment: .trailing)
                                Text(verbatim: word).font(KFont.mono(.callout))
                            }
                            .accessibilityElement(children: .combine)
                            .onScrollVisibilityChange(threshold: 0.9) { if $0, index == words.count - 1 { sawAll = true } }
                        }
                    }
                    .padding(16)
                    .background(Color.kPanel, in: .rect(cornerRadius: 12))
                    .overlay { RoundedRectangle(cornerRadius: 12).stroke(Color.kLine) }
                    .privacySensitive()
                    Button {
                        // Off the clipboard in two minutes, and never on another device.
                        UIPasteboard.general.setItems([["public.utf8-plain-text": words.joined(separator: " ")]], options: [.localOnly: true, .expirationDate: Date(timeIntervalSinceNow: 120)])
                        copied = true
                    } label: { KLabel(copied ? "Copied for two minutes" : "Copy", glyph: copied ? .done : .copy) }
                        .frame(minHeight: 44)
                } else {
                    Button { isShown = true } label: { KLabel("Show the words", glyph: .show) }.frame(minHeight: 44)
                    Text("Whoever reads them can open all your notes. Look around you first.").kMeta()
                }
            }
            .padding(28)
            .frame(maxWidth: 560)
            .frame(maxWidth: .infinity)
        }
        .background(Color.kBackground)
        .safeAreaInset(edge: .bottom) {
            if isFirst {
                if !sawAll { Text("Scroll to the last word to go on.").kMeta().padding(.horizontal, 28) }
                Button("I have kept them") { model.sync.phraseKept(); done() }
                    .buttonStyle(KPrimaryButtonStyle())
                    .accessibilityIdentifier("phrase-kept")
                    .disabled(!sawAll)
                    .padding(.horizontal, 28).padding(.vertical, 16).frame(maxWidth: 560)
                    .frame(maxWidth: .infinity)
                    .background(Color.kBackground)
            }
        }
        .onAppear { words = model.sync.phrase?.split(separator: " ").map(String.init) ?? [] }
    }
}

/// iCloud or a server on this device: how it is, who the person is there and how to stop.
struct CarrierScreen: View {
    let carrier: SyncCarrierInfo
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var savedName = ""
    @State private var devices: [SyncDevice]?
    @State private var problem: SyncProblem?
    @State private var signingOut: SyncDevice?
    @State private var stops = false
    @State private var deletes = false
    @State private var deletesAnyway = false

    private var sync: SyncCenter { model.sync }

    var body: some View {
        KForm {
            Section {
                SyncHeading(glyph: carrier.isServer ? .home : .cloud, title: Text(verbatim: carrier.name), message: Text(state.localizedDescription), isUrgent: trouble != nil)
                if sync.iCloudAsks, carrier.kind == .iCloud {
                    AsyncButton(problem: $problem) { try await sync.startICloudAgain() } label: { Text("Copy the notes of this device to iCloud").font(KFont.text(.body, .semibold)) }
                }
            } footer: {
                Group {
                if sync.iCloudAsks, carrier.kind == .iCloud { Text("Only the spaces that go through iCloud are copied. If this is not your iCloud account, sign in to yours in the Settings app instead.") }
                }.kMeta()
            }
            if carrier.isServer, trouble?.isOfCarrier != true { account }
            if problem != nil {
                Section {
                    ProblemRow(problem: problem)
                    if problem?.losesSomething == true { Button("Delete my account anyway…", role: .destructive) { deletesAnyway = true }.foregroundStyle(Color.kDanger) }
                }
            }
            Section {
                Button(carrier.isServer ? "Stop using this server here…" : "Stop using iCloud here…", role: .destructive) { stops = true }.foregroundStyle(Color.kDanger)
                if carrier.isServer { Button("Delete my account…", role: .destructive) { deletes = true }.foregroundStyle(Color.kDanger) }
            } footer: {
                Group {
                if carrier.isServer { Text("Your spaces stay on this device either way.") } else { Text("Your spaces stay on this device.") }
                }.kMeta()
            }
        }
        .navigationTitle(carrier.name)
        .navigationBarTitleDisplayMode(.inline)
        .confirmationDialog(carrier.isServer ? "Stop using this server here?" : "Stop using iCloud here?", isPresented: $stops, titleVisibility: .visible) {
            if links > 0 { Button("End the links and stop", role: .destructive) { stop(endingLinks: true) } }
            Button("Stop", role: .destructive) { stop(endingLinks: false) }
        } message: {
            Text(verbatim: whatStopping)
        }
        .confirmationDialog("Delete your account on \(carrier.name)?", isPresented: $deletes, titleVisibility: .visible) {
            Button("Delete my account", role: .destructive) {
                deleteAccount()
            }
        } message: { Text("The spaces only you are in are deleted there, and you leave those of other people. Every copy on your devices stays. This can't be undone.") }
        .confirmationDialog("Delete it and lose what is not here?", isPresented: $deletesAnyway, titleVisibility: .visible) {
            Button("Delete my account anyway", role: .destructive) { deleteAccount(anyway: true) }
        } message: { Text("What is only on the server is lost for good.") }
        .confirmationDialog("Sign out “\(signingOut?.name ?? "")”?", isPresented: Binding { signingOut != nil } set: { if !$0 { signingOut = nil } }, titleVisibility: .visible, presenting: signingOut) { device in
            Button("Sign out", role: .destructive) {
                problem = nil
                Task {
                    do { try await sync.signOut(device.id, on: carrier); await load() } catch { problem = SyncProblem(error) }
                }
            }
        } message: { _ in Text("It keeps the notes it has, and whoever can unlock it can come back in. If it was stolen, move your spaces to a new account: invite it as admin from here, make it the owner, and take this one out from there.") }
        .task { await load() }
        .refreshable { await load() }
    }

    private func deleteAccount(anyway: Bool = false) {
        problem = nil
        Task { do { try await sync.deleteAccount(on: carrier, anyway: anyway); dismiss() } catch { problem = SyncProblem(error) } }
    }

    /// What is wrong with it, if something is.
    private var trouble: SyncProblem? {
        (carrier.kind == .iCloud ? sync.mirrorProblem : nil) ?? sync.problems[carrier.id]
    }

    private var state: SyncProblem {
        trouble ?? SyncProblem("fine", carrier.isServer
            ? String(localized: "It carries your notes and can't read them")
            : String(localized: "Your notes go between your devices through your iCloud, and Apple can't read them"))
    }

    @ViewBuilder private var account: some View {
        Section {
            TextField("Your name", text: $name).textContentType(.name).submitLabel(.done).onSubmit(rename)
        } header: { Text("Your name there") } footer: { Group { Text("The people you share a space with see it.") }.kMeta() }
        if let code = sync.myCode {
            Section { AccountCode(code: code).listRowInsets(EdgeInsets()) } header: { Text("Your code") } footer: {
                Group {
                Text("Someone who lets you in a space may ask for it, to be sure that you are you. It is no secret.")
                }.kMeta()
            }
        }
        Section {
            if let devices {
                ForEach(devices, id: \.id) { device in
                    HStack {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(verbatim: device.name)
                            Text(device.current ? String(localized: "This device") : String(localized: "Used \(Date(timeIntervalSince1970: Double(device.lastSeenAt)).formatted(.relative(presentation: .named)))")).kMeta()
                        }
                        .accessibilityElement(children: .combine)
                        Spacer()
                        if !device.current { Button("Sign out") { signingOut = device }.buttonStyle(.bordered).font(KFont.text(.subheadline, .semibold)) }
                    }
                }
            } else if problem == nil { ProgressView().frame(maxWidth: .infinity) }
        } header: { Text("Your devices there") }
        Section {
            NavigationLink { NoteLinksScreen(carrier: carrier) } label: { KLabel("Links anyone can open", glyph: .link) }
        } footer: { Group { Text("Notes and spaces that anyone with their link can read.") }.kMeta() }
    }

    private func load() async {
        guard carrier.isServer, trouble?.isOfCarrier != true else { return }
        do {
            devices = try await sync.devices(on: carrier).sorted { ($0.current ? 1 : 0, $0.lastSeenAt) > ($1.current ? 1 : 0, $1.lastSeenAt) }
            savedName = try await sync.myName(on: carrier)
            if name.isEmpty { name = savedName }
        } catch { problem = SyncProblem(error) }
    }

    private var links: Int { sync.linksWorking(on: carrier) }

    private var whatStopping: String {
        let stays = String(localized: "Its spaces stay here and stop syncing. This device keeps your recovery phrase, to come back.")
        if links == 0 { return stays }
        return stays + " " + String(localized: "\(links) links anyone can open were made on this device. They go on working, and after this they can't be ended from here.")
    }

    private func stop(endingLinks: Bool) {
        problem = nil
        Task {
            do {
                let left = try await sync.remove(carrier, endingLinks: endingLinks)
                dismiss()
                model.sayLinksGoOn(left)
            } catch { problem = SyncProblem(error) }
        }
    }

    private func rename() {
        let wanted = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !wanted.isEmpty, wanted != savedName else { return }
        problem = nil
        Task { do { try await sync.rename(wanted, on: carrier); savedName = wanted } catch { problem = SyncProblem(error) } }
    }
}
