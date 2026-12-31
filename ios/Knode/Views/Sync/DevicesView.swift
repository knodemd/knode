import KnodeCore
import SwiftUI

/// The person's devices, and the spaces of this one and of the others.
struct DevicesScreen: View {
    @Environment(AppModel.self) private var model
    @State private var problem: SyncProblem?
    @State private var connects = false
    @State private var showsPhrase = false
    @State private var isLooking = false

    private var sync: SyncCenter { model.sync }

    var body: some View {
        KForm {
            if sync.servers.isEmpty {
                Section {
                    SyncHeading(
                        glyph: .connect, title: Text("Your notes on all your devices"),
                        message: Text("Connect your Mac once, and your notes stay the same on both. They are encrypted before they leave this device.")
                    )
                    Button("Connect to my Mac") { connects = true }.buttonStyle(KPrimaryButtonStyle()).padding(.vertical, 6).accessibilityIdentifier("connect")
                }
            }
            if sync.phraseUnseen {
                Section {
                    Button { showsPhrase = true } label: { KLabel("Keep your recovery phrase", glyph: .key) }
                } footer: { Group { Text("You have not kept it yet. Without it, nobody can open your notes if you lose your devices.") }.kMeta() }
            }
            ForEach(sync.carriers.filter { sync.problems[$0.id].map { !$0.isOffline } ?? false }) { carrier in
                Section {
                    ProblemRow(problem: sync.problems[carrier.id], comesIntoView: false)
                    if carrier.isServer { Button { connects = true } label: { Text("Connect again").font(KFont.text(.body, .semibold)) } }
                    NavigationLink("What to do") { CarrierScreen(carrier: carrier) }
                } header: { Text(carrier.name) }
            }
            if sync.iCloudAsks, let carrier = sync.iCloud {
                Section {
                    ProblemRow(problem: sync.mirrorProblem, comesIntoView: false)
                    NavigationLink("What to do") { CarrierScreen(carrier: carrier) }
                } header: { Text("iCloud") }
            }
            ForEach(sync.servers.filter { sync.problems[$0.id]?.isOfCarrier != true }) { carrier in
                DevicesSection(carrier: carrier, isOnly: sync.servers.count == 1)
            }
            OffersSection(isLooking: isLooking, problem: $problem)
            Section {
                ForEach(model.spaces) { space in
                    NavigationLink { SpaceSyncScreen(space: space) } label: { SpaceSyncRow(space: space) }
                }
            } header: { Text("Spaces on this device") }
            Section {
                NavigationLink { AdvancedSyncScreen() } label: { KLabel("Advanced", glyph: .settings) }.accessibilityIdentifier("advanced")
            } footer: { Group { Text("Servers, iCloud and your recovery phrase.") }.kMeta() }
        }
        .navigationTitle("Devices")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await sync.becomeActive() }
        .sheet(isPresented: $connects) { ConnectView().environment(model).knodeStyle() }
        .sheet(isPresented: $showsPhrase) { PhraseView().environment(model).knodeStyle() }
        .task {
            guard sync.canJoinICloud else { return }
            // Their other device left the phrase: nothing to type, and nothing of this one is sent.
            isLooking = true
            do { try await sync.setUpICloud() } catch { problem = SyncProblem(error) }
            isLooking = false
        }
    }
}

/// The devices that use one server, with this one first.
struct DevicesSection: View {
    let carrier: SyncCarrierInfo
    /// The only server: its name says nothing.
    var isOnly = true
    @Environment(AppModel.self) private var model
    @State private var devices: [SyncDevice]?
    @State private var problem: SyncProblem?
    @State private var renaming: SyncDevice?
    @State private var removing: SyncDevice?
    @State private var name = ""

    private var sync: SyncCenter { model.sync }

    var body: some View {
        Section {
            if let away { ProblemRow(problem: away, comesIntoView: false) }
            ForEach(devices ?? [], id: \.id) { device in row(device) }
            if devices == nil, away == nil, problem == nil { ProgressView().frame(maxWidth: .infinity) }
            ProblemRow(problem: problem)
        } header: { isOnly ? Text("Your devices") : Text("Your devices on \(carrier.name)") }
        .task(id: sync.problems[carrier.id]) { await load() }
        .alert("Rename this device", isPresented: Binding { renaming != nil } set: { if !$0 { renaming = nil } }, presenting: renaming) { device in
            TextField("Name", text: $name)
            Button("Cancel", role: .cancel) {}
            Button("Rename") {
                let wanted = name.trimmingCharacters(in: .whitespacesAndNewlines)
                if !wanted.isEmpty, wanted != device.name { attempt { try await sync.renameDevice(device.id, to: wanted, on: carrier) } }
            }
        }
        .confirmationDialog("Remove “\(removing?.name ?? "")”?", isPresented: Binding { removing != nil } set: { if !$0 { removing = nil } }, titleVisibility: .visible, presenting: removing) { device in
            Button("Remove", role: .destructive) { attempt { try await sync.signOut(device.id, on: carrier) } }
        } message: { _ in Text("It stops syncing. It keeps the notes it has, and whoever can unlock it can come back in. If it was stolen, move your spaces to a new account: invite it as admin from here, make it the owner, and take this one out from there.") }
    }

    private func row(_ device: SyncDevice) -> some View {
        HStack {
            VStack(alignment: .leading, spacing: 3) {
                Text(verbatim: device.name)
                Text(device.current ? String(localized: "This device") : String(localized: "Used \(Date(timeIntervalSince1970: Double(device.lastSeenAt)).formatted(.relative(presentation: .named)))"))
                    .font(KFont.text(.footnote, device.current ? .semibold : .regular)).foregroundStyle(device.current ? Color.kAccent : Color.kMuted)
            }
            .accessibilityElement(children: .combine)
            Spacer()
            Menu {
                Button { name = device.name; renaming = device } label: { KLabel("Rename…", glyph: .edit) }
                if !device.current { Button(role: .destructive) { removing = device } label: { KLabel("Remove…", glyph: .delete) }.tint(.red) }
            } label: { Glyph(.more, points: 17.5).foregroundStyle(Color.kMuted).frame(minWidth: 44, minHeight: 44).contentShape(.rect) }
                .accessibilityLabel("Options for \(device.name)")
        }
    }

    /// Its computer does not answer, which mends itself.
    private var away: SyncProblem? {
        guard let problem = sync.problems[carrier.id], problem.isOffline else { return nil }
        return .macAway(carrier) ?? problem
    }

    private func attempt(_ work: @escaping @MainActor () async throws -> Void) {
        problem = nil
        Task { do { try await work(); await load() } catch { say(error) } }
    }

    private func load() async {
        guard sync.problems[carrier.id]?.isOfCarrier != true else { return }
        do {
            devices = try await sync.devices(on: carrier).sorted { ($0.current ? 1 : 0, $0.lastSeenAt) > ($1.current ? 1 : 0, $1.lastSeenAt) }
            problem = nil
        } catch { say(error) }
    }

    private func say(_ error: any Error) {
        let found = SyncProblem(error)
        // Said once, at the top.
        problem = found.isOffline ? (away == nil ? .macAway(carrier) ?? found : nil) : found
    }
}
