import KnodeCore
import SwiftUI

struct SettingsView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var person = ""

    var body: some View {
        NavigationStack {
            KForm {
                Section {
                    LabeledContent("Your name") {
                        TextField("Me", text: $person).multilineTextAlignment(.trailing).textContentType(.name).submitLabel(.done).onSubmit(savePerson)
                    }
                } footer: { Text("Written in the history of every note you change.") }
                Section {
                    NavigationLink { SyncView() } label: {
                        LabeledContent {
                            Text(model.sync.status(of: model.space.id).title).foregroundStyle(Color.kMuted)
                        } label: { KLabel("Sync", glyph: .cloud) }
                    }
                }
                Section {
                    ForEach(model.spaces) { space in
                        NavigationLink { SpaceSettingsView(space: space) } label: {
                            HStack(spacing: 12) {
                                SpaceIconView(icon: space.icon)
                                Text(space.name)
                                Spacer()
                                if space.id == model.space.id { Text("Open now").kMeta() }
                            }
                        }
                    }
                    NavigationLink { NewSpaceForm() } label: { KLabel("New Space", glyph: .add) }
                } header: { Text("Spaces") }
                Section {
                    Link(destination: URL(string: "https://knode.md/docs")!) { KLabel("Documentation", glyph: .help) }
                    Link(destination: URL(string: "https://github.com/knodemd/knode")!) { KLabel("Source code", glyph: .code) }
                    LabeledContent("Version", value: Self.version)
                }
            }
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
        .onAppear { person = model.library.settings.hasPerson ? model.library.settings.person : "" }
        .onDisappear(perform: savePerson)
    }

    private func savePerson() { model.setPerson(person) }

    private static var version: String {
        Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? ""
    }
}

/// Where the space is kept, in full words. With a carrier plugged in it shows how that one does.
struct SyncView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let status = model.sync.status(of: model.space.id)
        KForm {
            Section {
                VStack(alignment: .leading, spacing: 12) {
                    Glyph(status.glyph, points: 35).foregroundStyle(Color.kBrand).accessibilityHidden(true)
                    Text(status.title).font(KFont.text(.title3, .semibold))
                    Text(explanation(status)).font(KFont.text(.subheadline)).foregroundStyle(Color.kMuted)
                }
                .padding(.vertical, 8)
                .accessibilityElement(children: .combine)
            }
            if let name = model.sync.name {
                Section {
                    LabeledContent("Through", value: name)
                    Button("Sync Now") { Task { await model.sync.syncNow(model.space.id) } }
                }
            }
        }
        .navigationTitle("Sync")
    }

    private func explanation(_ status: SyncStatus) -> String {
        switch status {
        case .localOnly: String(localized: "Your spaces are kept on this device and in its backups. They don't reach your other devices yet.")
        case .syncing: String(localized: "Sending and receiving changes, encrypted from end to end.")
        case .upToDate(let date): String(localized: "Everything was the same on your devices \(date.formatted(.relative(presentation: .named))).")
        case .offline(let waiting): String(localized: "\(waiting) changes wait on this device until there is a connection.")
        case .needsAttention(let message): message
        }
    }
}

struct SpaceSettingsView: View {
    let space: SpaceRef
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var icon: String?
    @State private var size: Int64?
    @State private var removing = false

    var body: some View {
        KForm {
            Section("Name") { TextField("Name", text: $name).submitLabel(.done).onSubmit(rename) }
            Section("Icon") { IconPicker(icon: $icon) }
            if let size { Section { LabeledContent("Size on this device", value: size.formatted(.byteCount(style: .file))) } }
            if model.spaces.count > 1 {
                Section {
                    Button("Delete Space…", role: .destructive) { removing = true }.disabled(isRecordingHere)
                } footer: { Text(isRecordingHere ? "A recording is going into this space. Stop it first." : "Deletes every note and file in it from this device.") }
            }
        }
        .navigationTitle(space.name)
        .task {
            name = space.name
            icon = space.icon
            let isOpen = space.id == model.space.id
            let store = isOpen ? model.store : model.library.store(for: space)
            size = try? await store.size()
            if !isOpen { await store.release() }
        }
        .onChange(of: icon) { old, new in
            if new != model.spaces.first(where: { $0.id == space.id })?.icon { Task { await model.setIcon(new, of: space) } }
        }
        .onDisappear(perform: rename)
        .confirmationDialog("Delete “\(space.name)”?", isPresented: $removing, titleVisibility: .visible) {
            Button("Delete Space", role: .destructive) {
                name = space.name
                Task { await model.remove(space); dismiss() }
            }
        } message: { Text("This can't be undone.") }
    }

    private var isRecordingHere: Bool { model.recorder.isBusy(with: space.id) }

    private func rename() {
        let name = name
        guard !name.isEmpty, model.spaces.contains(where: { $0.id == space.id }) else { return }
        Task { await model.rename(space, to: name) }
    }
}

private struct IconPicker: View {
    @Binding var icon: String?
    private let icons: [String?] = [nil, "🌱", "💼", "🏠", "📚", "🧠", "🔬", "🎨", "🎵", "✈️", "🧪", "📝", "⭐️"]

    var body: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 48))], spacing: 8) {
            ForEach(icons, id: \.self) { choice in
                Button { icon = choice } label: {
                    SpaceIconView(icon: choice, points: 24)
                        .frame(width: 46, height: 46)
                        .background(icon == choice ? Color.kHighlight : .clear, in: .rect(cornerRadius: 12))
                }
                .buttonStyle(.plain)
                .accessibilityLabel(choice ?? String(localized: "Knode mark"))
                .accessibilityAddTraits(icon == choice ? .isSelected : [])
            }
        }
        .padding(.vertical, 4)
    }
}

/// A new space, as a sheet of its own.
struct NewSpaceView: View {
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            NewSpaceForm()
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
        .presentationDetents([.medium, .large])
    }
}

private struct NewSpaceForm: View {
    @Environment(AppModel.self) private var model
    @State private var name = ""
    @State private var icon: String?
    @State private var creating = false
    @FocusState private var focused: Bool

    var body: some View {
        KForm {
            Section {
                TextField("Name", text: $name).focused($focused).submitLabel(.done).onSubmit(create).accessibilityIdentifier("space-name")
            } footer: { Text("One space for each part of your life you keep apart. What is in one is never seen from another.") }
            Section("Icon") { IconPicker(icon: $icon) }
        }
        .navigationTitle("New Space")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .confirmationAction) {
                Button("Create", action: create).disabled(creating || name.trimmingCharacters(in: .whitespaces).isEmpty)
            }
        }
        .onAppear { focused = true }
    }

    private func create() {
        guard !creating, !name.trimmingCharacters(in: .whitespaces).isEmpty else { return }
        creating = true
        Task {
            if await model.createSpace(named: name, icon: icon) { model.sheet = nil }
            creating = false
        }
    }
}

/// The first screen of a new install.
struct WelcomeView: View {
    @Environment(AppModel.self) private var model
    @State private var name = ""

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 28) {
                Glyph(.knode, points: 56).foregroundStyle(Color.kBrand).accessibilityHidden(true)
                Text("One memory for you and your AI").font(KFont.text(.largeTitle, .semibold)).tracking(-0.6)
                    .accessibilityAddTraits(.isHeader)
                VStack(alignment: .leading, spacing: 22) {
                    point(.edit, "Write what matters", "Notes in Markdown, linked to each other, saved by themselves.")
                    point(.export, "Save from any app", "Share a page, a photo or a file with Knode and it lands in your space.")
                    point(.microphone, "Say it instead", "Record a thought or a meeting. It becomes text on this device.")
                }
                TextField("Your name", text: $name)
                    .textContentType(.givenName).submitLabel(.done)
                    .padding(.horizontal, 16).frame(minHeight: 52)
                    .background(Color.kPanel, in: .rect(cornerRadius: 12))
                    .overlay { RoundedRectangle(cornerRadius: 12).stroke(Color.kLine) }
            }
            .padding(28)
            .padding(.top, 20)
            .frame(maxWidth: 560)
            .frame(maxWidth: .infinity)
        }
        .scrollBounceBehavior(.basedOnSize)
        .background(Color.kBackground)
        .safeAreaInset(edge: .bottom) {
            Button("Start") {
                Task { await model.welcome(person: name) }
            }
            .buttonStyle(KPrimaryButtonStyle())
            .accessibilityIdentifier("start")
            .padding(.horizontal, 28).padding(.vertical, 16)
            .frame(maxWidth: 560)
        }
        .interactiveDismissDisabled()
    }

    private func point(_ glyph: KGlyph, _ title: LocalizedStringKey, _ text: LocalizedStringKey) -> some View {
        HStack(alignment: .top, spacing: 16) {
            Glyph(glyph, points: 24.5).foregroundStyle(Color.kBrand).frame(width: 28).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(title).font(KFont.text(.body, .semibold))
                Text(text).font(KFont.text(.subheadline)).foregroundStyle(Color.kMuted)
            }
        }
        .accessibilityElement(children: .combine)
    }
}
