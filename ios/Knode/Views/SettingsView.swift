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
                } footer: { Text("Written in the history of every note you change.").kMeta() }
                Section {
                    NavigationLink { DevicesScreen() } label: { KLabel("Devices", glyph: .cloud) }.accessibilityIdentifier("devices")
                    NavigationLink { SharingScreen() } label: { KLabel("Sharing", glyph: .people) }.accessibilityIdentifier("sharing")
                    NavigationLink { MeaningView() } label: {
                        LabeledContent { Text(model.meaning.state.title).foregroundStyle(Color.kMuted) } label: { KLabel("Search by meaning", glyph: .search) }
                    }
                    .accessibilityIdentifier("meaning")
                    if model.watch.isPaired {
                        NavigationLink { WatchSettingsView() } label: { KLabel("Apple Watch", glyph: .microphone) }
                    }
                    NavigationLink { TranscriptsView() } label: {
                        LabeledContent { Text(model.recorder.speech.title).foregroundStyle(Color.kMuted) } label: { KLabel("Better transcripts", glyph: .microphone) }
                    }
                    .accessibilityIdentifier("transcripts")
                }
                Section {
                    ForEach(model.spaces) { space in
                        NavigationLink { SpaceSettingsView(space: space) } label: {
                            HStack(spacing: 12) {
                                SpaceIconView(icon: space.icon)
                                Text(space.name)
                                Spacer()
                                if space.id == model.space.id { Text("Open now").kMeta() }
                                SyncSign(status: model.sync.status(of: space.id))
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
        .labelStyle(RowLabelStyle())
        .onAppear { person = model.library.settings.hasPerson ? model.library.settings.person : "" }
        .onDisappear(perform: savePerson)
    }

    private func savePerson() { model.setPerson(person) }

    private static var version: String {
        Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? ""
    }
}

/// The label of a row, with its icon over the words in the largest text sizes: beside them, it
/// leaves so little room that the words are split.
private struct RowLabelStyle: LabelStyle {
    @Environment(\.dynamicTypeSize) private var size

    func makeBody(configuration: Configuration) -> some View {
        if size.isAccessibilitySize {
            VStack(alignment: .leading, spacing: 8) {
                configuration.icon
                configuration.title
            }
        } else { Label(configuration) }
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
    @State private var isElsewhere = false

    var body: some View {
        KForm {
            if model.sync.canWrite(in: space.id) {
                Section("Name") { TextField("Name", text: $name).submitLabel(.done).onSubmit(rename) }
                Section("Icon") { IconPicker(icon: $icon) }
            }
            Section {
                NavigationLink { SpaceSyncScreen(space: space) } label: {
                    LabeledContent {
                        Text(model.sync.status(of: space.id).title).foregroundStyle(Color.kMuted)
                    } label: { KLabel("Sync and people", glyph: .cloud) }
                }
            }
            if let size { Section { LabeledContent("Size on this device", value: size.formatted(.byteCount(style: .file))) } }
            if model.spaces.count > 1 {
                Section {
                    Button("Delete Space…", role: .destructive) {
                        Task {
                            isElsewhere = await model.sync.isElsewhere(space.id)
                            removing = true
                        }
                    }.disabled(isRecordingHere)
                } footer: { Text(isRecordingHere ? "A recording is going into this space. Stop it first."
                    : model.sync.carrier(of: space.id) == nil ? "Deletes every note and file in it from this device."
                    : isElsewhere ? "Deletes it from this device only. It stays on your other devices and with the people in it."
                    : "Deletes it from this device. It is not all on your other devices or with other people, so something may be only here.").kMeta() }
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
            isElsewhere = await model.sync.isElsewhere(space.id)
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
        } message: {
            Text(isElsewhere || model.sync.carrier(of: space.id) == nil ? "This can't be undone."
                : "Not everything in it is somewhere else, so this may be the only copy. This can't be undone.")
        }
    }

    private var isRecordingHere: Bool { model.recorder.isBusy(with: space.id) }

    private func rename() {
        let name = name
        guard !name.isEmpty, model.sync.canWrite(in: space.id), model.spaces.contains(where: { $0.id == space.id }) else { return }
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
            } footer: { Text("One space for each part of your life you keep apart. What is in one is never seen from another.").kMeta() }
            Section("Icon") { IconPicker(icon: $icon) }
        }
        .navigationTitle("New Space")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .confirmationAction) {
                // The colour of the text of the app would hide that it is disabled.
                Button("Create", action: create).foregroundStyle(canCreate ? Color.kText : Color.kMuted.opacity(0.5)).disabled(!canCreate)
            }
        }
        .onAppear { focused = true }
    }

    private var canCreate: Bool { !creating && !name.trimmingCharacters(in: .whitespaces).isEmpty }

    private func create() {
        guard canCreate else { return }
        creating = true
        Task {
            if await model.createSpace(named: name, icon: icon) { model.sheet = nil }
            creating = false
        }
    }
}
