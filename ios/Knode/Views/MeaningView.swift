import KnodeCore
import SwiftUI

extension MeaningCenter.State {
    /// In one or two words, for the list of settings.
    var title: LocalizedStringResource {
        switch self {
        case .off: "Off"
        case .downloading, .preparing: "Downloading"
        case .waitingForNetwork: "Waiting for Wi-Fi"
        case .stopped: "Stopped"
        case .on: "On"
        case .failed: "Needs you"
        }
    }
}

/// Search by meaning: what it is, its download, and how far the notes are indexed.
struct MeaningView: View {
    @Environment(AppModel.self) private var model
    @State private var deleting = false

    private var meaning: MeaningCenter { model.meaning }

    var body: some View {
        @Bindable var meaning = model.meaning
        KForm {
            Section {
                SyncHeading(glyph: .search, title: Text("Find notes by what they mean"),
                            message: Text("Look for “dinner ideas” and find a recipe that never says dinner, also when it is in another language. It works on this device: what you write and what you search never leave it."))
            }
            switch meaning.state {
            case .off:
                Section {
                    Button("Turn On and Download") { meaning.turnOn() }.accessibilityIdentifier("meaning-on")
                    mobileData
                } footer: {
                    Text("It needs a search model of \(bytes(meaning.size)), downloaded once from huggingface.co. It takes about half of that here, and is not in your backups. Until you turn it on, search is by words.").kMeta()
                }
            case .downloading, .waitingForNetwork, .preparing:
                Section {
                    progress
                    if meaning.state != .preparing {
                        mobileData
                        Button("Stop") { meaning.stopDownload() }
                    }
                } footer: { Text("You can leave Knode meanwhile. Search is by words until it is ready.").kMeta() }
            case .stopped:
                Section {
                    LabeledContent("Downloaded", value: "\(bytes(meaning.arrived)) / \(bytes(meaning.size))")
                    Button("Continue") { meaning.download() }
                    mobileData
                }
                delete("Delete What Was Downloaded…")
            case .failed(let message):
                Section {
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        Glyph(.warning, points: 14, beside: .subheadline).foregroundStyle(Color.kDanger).accessibilityHidden(true)
                        Text(message).font(KFont.text(.subheadline))
                    }
                    .accessibilityElement(children: .combine)
                    Button("Try Again") { meaning.download() }
                } footer: { Text("Search goes on by words.").kMeta() }
                delete("Delete What Was Downloaded…")
            case .on:
                Section {
                    ForEach(model.spaces) { space in
                        if let index = meaning.indexes[space.id] { SpaceIndexRow(space: space, index: index) }
                    }
                } header: { Text("Your notes") } footer: { holdReason.kMeta() }
                delete("Turn Off and Delete the Model…")
            }
        }
        .navigationTitle("Search by meaning")
        .navigationBarTitleDisplayMode(.inline)
        .confirmationDialog("Delete the search model?", isPresented: $deleting, titleVisibility: .visible) {
            Button("Delete", role: .destructive) { Task { await meaning.delete() } }
        } message: { Text("Your notes stay as they are, and search is by words. You can download it again.") }
    }

    private var mobileData: some View {
        @Bindable var meaning = model.meaning
        return Toggle("Use mobile data too", isOn: $meaning.mobileData)
    }

    @ViewBuilder private var progress: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(what).font(KFont.text(.body, .semibold))
            if meaning.state == .preparing { ProgressView().progressViewStyle(.linear) } else {
                ProgressView(value: Double(meaning.arrived), total: Double(max(meaning.size, 1)))
                Text(verbatim: "\(bytes(meaning.arrived)) / \(bytes(meaning.size))").kMeta().monospacedDigit()
            }
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
    }

    private var what: LocalizedStringResource {
        switch meaning.state {
        case .preparing: "Checking what arrived"
        case .waitingForNetwork where meaning.mobileData: "Waiting for a connection"
        case let state: state.title
        }
    }

    private func delete(_ title: LocalizedStringKey) -> some View {
        Section { Button(title, role: .destructive) { deleting = true } }
    }

    private var holdReason: Text {
        switch meaning.hold {
        case .lowPower: Text("It waits while Low Power Mode is on.")
        case .heat: Text("It waits until this device cools down.")
        case .memory: Text("It waits a moment: other things need the memory.")
        case .recording: Text("It waits until the recording ends.")
        case nil: Text("New and changed notes are indexed while Knode is open, and now and then while this device charges.")
        }
    }

    private func bytes(_ count: Int64) -> String { count.formatted(.byteCount(style: .file)) }
}

private struct SpaceIndexRow: View {
    var space: SpaceRef
    var index: MeaningIndex

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 12) {
                SpaceIconView(icon: space.icon)
                Text(space.name)
                Spacer()
                if index.waiting == 0 { Text("Ready").kMeta() } else {
                    Text("\(Int(index.notes - index.waiting)) of \(Int(index.notes))").kMeta().monospacedDigit()
                }
            }
            if index.waiting > 0 { ProgressView(value: Double(index.notes - index.waiting), total: Double(max(index.notes, 1))) }
        }
        .accessibilityElement(children: .combine)
    }
}
