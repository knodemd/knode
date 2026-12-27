import KnodeCore
import SwiftUI

/// One space: how it stands, where else it is, and who is in it.
struct SpaceSyncScreen: View {
    let space: SpaceRef
    @Environment(AppModel.self) private var model
    @State private var problem: SyncProblem?
    @State private var explainsICloud = false
    @State private var stops = false
    @State private var changesKey = false
    @State private var addsServer = false
    @State private var invites = false
    @State private var links = false
    @State private var storage: CloudStorage?

    private var sync: SyncCenter { model.sync }

    var body: some View {
        let status = sync.status(of: space.id)
        let carrier = sync.carrier(of: space.id)
        KForm {
            Section {
                SyncHeading(glyph: status.glyph, title: Text(status.title), message: Text(explanation(status)), isUrgent: status.needsPerson)
                action(status)
                if let report = sync.reports[space.id] { details(report) }
            }
            if case .over = status { EmptyView() } else if let carrier { on(carrier) } else { off }
            if let carrier, carrier.isServer, !isOver(status) {
                Section {
                    NavigationLink { PeopleScreen(space: space) } label: {
                        let waiting = Int(sync.reports[space.id]?.peopleWaiting ?? 0)
                        HStack {
                            KLabel("People", glyph: .people)
                            Spacer()
                            if waiting > 0, sync.role(in: space.id)?.runsPeople == true { Text("\(waiting) waiting").kMeta() }
                        }
                    }
                    Button { links = true } label: { KLabel("Let anyone read it…", glyph: .link) }
                }
                if let storage { room(storage) }
            } else if !isOver(status) {
                Section {
                    Button { invites = true } label: { KLabel("Invite someone…", glyph: .people) }
                }
            }
            if problem != nil { Section { ProblemRow(problem: problem) } }
        }
        .navigationTitle(space.name)
        .navigationBarTitleDisplayMode(.inline)
        .sheet(isPresented: $explainsICloud) { ICloudIntro(space: space).environment(model).knodeStyle() }
        .sheet(isPresented: $links) { NewSpaceLinkView(space: space).environment(model).knodeStyle() }
        .task(id: carrier?.id) { storage = carrier?.isServer == true ? await sync.cloudStorage(of: space.id) : nil }
        .sheet(isPresented: $addsServer) { ServerSetupView(space: space).environment(model).knodeStyle() }
        .sheet(isPresented: $invites) { NavigationStack { InviteView(space: space) }.environment(model).knodeStyle() }
        .confirmationDialog("Stop syncing “\(space.name)” here?", isPresented: $stops, titleVisibility: .visible) {
            Button("Stop syncing", role: .destructive) { attempt { try await sync.turnOff(space.id) } }
        } message: { Text("Its notes stay on this device and everywhere else. What changes from now on stays where it is written.") }
        .confirmationDialog("Change the key?", isPresented: $changesKey, titleVisibility: .visible) {
            Button("Change the key") { attempt { try await sync.changeKey(of: space.id) } }
        } message: { Text("What is written from now on is locked with a new key that everyone in the space gets. What is held back still waits for the old one.") }
    }

    private func isOver(_ status: SyncStatus) -> Bool { if case .over = status { true } else { false } }

    private func attempt(_ work: @escaping @MainActor () async throws -> Void) {
        problem = nil
        Task { do { try await work() } catch { problem = SyncProblem(error) } }
    }

    // MARK: How it stands

    private func explanation(_ status: SyncStatus) -> String {
        switch status {
        case .localOnly: String(localized: "Its notes are kept on this device and in its backups, and go nowhere else.")
        case .waiting, .syncing: String(localized: "Sending and receiving what changed.")
        case .upToDate(let date): String(localized: "Everything is sent and received. Last time: \(date.ago.prefix(1).lowercased() + date.ago.dropFirst()).")
        case .incomplete: String(localized: "Knode knows of changes that are not here yet. They come by themselves when the device that made them is on.")
        case .offline(let waiting):
            waiting ? String(localized: "What you wrote waits on this device and is sent when there is a connection.") : String(localized: "Everything you wrote was sent. What others write arrives when there is a connection.")
        case .needsAttention(let problem): problem.localizedDescription
        case .over(let deleted): SyncProblem(deleted ? "space_deleted" : "gone").localizedDescription
        }
    }

    @ViewBuilder private func action(_ status: SyncStatus) -> some View {
        switch status {
        case .needsAttention, .offline, .incomplete:
            if sync.iCloudAsks, let carrier = sync.iCloud, sync.carrier(of: space.id) == carrier {
                NavigationLink("What to do") { CarrierScreen(carrier: carrier) }
            } else {
                AsyncButton(problem: $problem) { await sync.tryAgain(space.id) } label: { Text("Try again").font(KFont.text(.body, .semibold)) }
            }
        case .over: Button("Keep my copy") { sync.forget(space.id) }.font(KFont.text(.body, .semibold))
        case .upToDate: AsyncButton(problem: $problem) { await sync.sync(space.id) } label: { Text("Sync now").font(KFont.text(.body, .semibold)) }
        case .localOnly, .waiting, .syncing: EmptyView()
        }
    }

    @ViewBuilder private func details(_ report: SyncReport) -> some View {
        if report.keptHere > 0 {
            detail(.`private`, Text("\(Int(report.keptHere)) changes stayed on this device, because you can only read this space now."))
        }
        if !report.keysMissing.isEmpty {
            detail(.key, Text("A key of this space has not arrived, and what is locked with it waits. Ask the people in the space to open Knode."))
            if sync.role(in: space.id)?.runsPeople == true { Button("Change the key…") { changesKey = true }.font(KFont.text(.body, .semibold)) }
        }
        if !report.refused.isEmpty {
            detail(.warning, Text("\(report.refused.count) things could not be used. Knode left them out to keep your notes safe."))
            // The reasons of the core are in English and for whoever looks into it.
            DisclosureGroup("Technical details") {
                ForEach(report.refused.prefix(5), id: \.self) { Text(verbatim: $0).font(KFont.text(.footnote)).foregroundStyle(Color.kMuted) }
            }.font(KFont.text(.footnote))
        }
        if !report.keptNotes.isEmpty {
            detail(.note, Text("Someone erased notes you had changed: \(report.keptNotes.map { String(localized: "“\($0.title)”") }.formatted()). What you had is in Recently Deleted for 30 days, only on this device."))
            Button("Show my copy") {
                attempt {
                    await model.open(space)
                    model.section = .deleted
                    model.sheet = nil
                    try await sync.keptSeen(report.keptNotes, in: space.id)
                }
            }.font(KFont.text(.body, .semibold))
            Button("Got it") { attempt { try await sync.keptSeen(report.keptNotes, in: space.id) } }.font(KFont.text(.body, .semibold))
        }
        if report.missingFiles > 0 {
            detail(.attach, Text("\(Int(report.missingFiles)) attached files are not on this device. Each one comes when you open its note."))
        }
        if report.snapshotRefused != nil || report.leftOut > 0 {
            detail(.warning, Text("Something in this space can't travel. Everything else does."))
        }
    }

    /// What it takes on the server, and what is left there.
    private func room(_ storage: CloudStorage) -> some View {
        Section {
            // The server counts a moment later what it was just sent.
            if storage.space > 0 { LabeledContent("On the server", value: Self.size(storage.space)) }
        } footer: {
            Group {
                if let limit = storage.limit {
                    if storage.used >= limit { Text("There is no room left there: what is new stays on this device.") }
                    else if storage.almostFull { Text("It is almost full there: \(Self.size(storage.used)) of \(Self.size(limit)). When it is, what is new stays on this device.") }
                    else if storage.countsForYou { Text("Encrypted. All your spaces and links there use \(Self.size(storage.used)) of \(Self.size(limit)).") }
                    else { Text("Encrypted. You sent \(Self.size(storage.used)) of the \(Self.size(limit)) you may add to this space.") }
                } else { Text("Encrypted. That server sets you no limit.") }
            }.kMeta()
        }
    }

    private static func size(_ bytes: UInt64) -> String { Int64(clamping: bytes).formatted(.byteCount(style: .file)) }

    private func detail(_ glyph: KGlyph, _ text: Text) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Glyph(glyph, points: 14, beside: .subheadline).foregroundStyle(Color.kMuted).accessibilityHidden(true)
            text.font(KFont.text(.subheadline))
        }
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityElement(children: .combine)
    }

    // MARK: Turning it on and off

    private func on(_ carrier: SyncCarrierInfo) -> some View {
        Section {
            Toggle(isOn: Binding { true } set: { if !$0 { stops = true } }) {
                if carrier.isServer { Text("On your other devices, through \(carrier.name)") } else { Text("On your other devices, through iCloud") }
            }
            .tint(Color.kBrand)
        } footer: {
                Group {
            if sync.isShared(space.id), sync.canWrite(in: space.id) { Text("Anyone you invite to this space reads what you write in it.") }
                }.kMeta()
            }
    }

    @ViewBuilder private var off: some View {
        Section {
            Toggle("On your other devices, through iCloud", isOn: Binding { false } set: { if $0 { turnOnICloud() } })
                .tint(Color.kBrand)
                .disabled(!sync.hasICloud)
        } footer: {
                Group {
            if sync.hasICloud { Text("Turn it on for this space on each device where you want it.") } else { Text("iCloud is not in this version of Knode. A Knode server does the same.") }
                }.kMeta()
            }
        Section {
            ForEach(sync.servers) { server in
                AsyncButton(problem: $problem) { try await sync.turnOn(space.id, through: server) } label: { Text("Sync through \(server.name)") }
            }
            Button { addsServer = true } label: { KLabel("Use a Knode server…", glyph: .add) }
        }
    }

    private func turnOnICloud() {
        if let carrier = sync.iCloud { attempt { try await sync.turnOn(space.id, through: carrier) } } else { explainsICloud = true }
    }
}
