import SwiftUI

/// Choosing what a space keeps of its photos, videos and audio: the original, a smaller copy or only
/// the text, for the files picked or all a source added; and putting back what was not kept.
struct SpaceMediaSheet: View {
    @Bindable var model: SpaceMediaModel
    var close: () -> Void
    /// Asks before anything is discarded.
    var confirm: (KConfirmation) -> Void
    @Environment(\.kTheme) private var theme

    var body: some View {
        KSheetSurface(width: 600) {
            KSheetTitle(kicker: "Storage", title: "What this space keeps",
                        message: "Photos, videos and audio take the most room. Keep the originals, smaller copies, or only the text read in them. Your own files outside Knode are never touched.",
                        close: close)
            if !model.isLoaded {
                HStack { Spacer(); KSpinner(); Spacer() }.padding(KSpace.x6)
            } else if model.files.isEmpty && model.discarded.isEmpty {
                KCard(padding: 0) {
                    KEmptyState(icon: .image, title: "No photos, videos or audio", message: "This space holds none.").frame(height: 180)
                }
            } else {
                if !model.files.isEmpty { fileList }
                if !model.discarded.isEmpty { discardedList }
            }
            if let progress = model.progress {
                KProgress(value: Double(progress.done) / Double(max(progress.total, 1)))
            }
            if let result = model.result { KExplanation(result) }
            if let error = model.errorMessage { KErrorText(error) }
        }
        .task { await model.load() }
    }

    private var fileList: some View {
        VStack(alignment: .leading, spacing: KSpace.x3) {
            HStack(spacing: KSpace.x3) {
                KDropdown(selection: $model.source, options: [KOption<String?>(nil, "Added by anyone")] + model.sources.map { KOption(Optional($0), StorageText.actor($0)) }, size: .small)
                    .frame(width: 200)
                Spacer()
                let all = Set(model.listed.map(\.id))
                KButton(model.selected == all ? "Select none" : "Select all", kind: .ghost, size: .small) {
                    model.selected = model.selected == all ? [] : all
                }
            }
            KCard(padding: KSpace.x2) {
                KScrollView {
                    LazyVStack(spacing: 2) {
                        ForEach(model.listed) { file in row(file) }
                    }
                }
                .frame(height: min(CGFloat(max(model.listed.count, 1)) * 44, 220))
            }
            KExplanation("A choice changes the files here now, also when you pick all that a source added. Files it adds later come with their originals.")
            HStack(spacing: KSpace.x2) {
                Text(selection).font(KFont.ui(12)).foregroundStyle(theme.muted)
                Spacer()
                KButton("Keep smaller copies", size: .small) { ask(.smaller) }
                    .disabled(model.isBusy || model.affected(by: .smaller).isEmpty)
                KButton("Keep only the text", kind: .destructive, size: .small) { ask(.text) }
                    .disabled(model.isBusy || model.affected(by: .text).isEmpty)
            }
        }
    }

    private var selection: String {
        let files = model.listed.filter { model.selected.contains($0.id) }
        return files.isEmpty ? "Select files" : "\(files.count) selected, \(StorageText.size(files.reduce(0) { $0 + $1.size }))"
    }

    private func row(_ file: MediaFile) -> some View {
        Toggle(isOn: Binding(get: { model.selected.contains(file.id) }, set: { on in
            if on { model.selected.insert(file.id) } else { model.selected.remove(file.id) }
        })) {
            HStack(spacing: KSpace.x2) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(file.title).font(KFont.ui(13, .medium)).foregroundStyle(theme.fg).lineLimit(1)
                    Text(detail(file)).font(KFont.ui(11)).foregroundStyle(theme.muted).lineLimit(1)
                }
                Spacer(minLength: KSpace.x2)
                Text(StorageText.size(file.size)).font(KFont.ui(12)).foregroundStyle(theme.muted).monospacedDigit()
            }
        }
        .toggleStyle(KCheckboxStyle())
        .disabled(!file.hasText || model.isBusy)
        .padding(.horizontal, KSpace.x2)
        .frame(height: 42)
    }

    private func detail(_ file: MediaFile) -> String {
        if !file.hasText { return "\(file.name), not read yet: its original stays" }
        return file.isSmaller ? "\(file.name), smaller copy" : file.name
    }

    private var discardedList: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            KSectionLabel("Can be put back") {
                KButton("Free now", icon: .delete, kind: .ghost, size: .small) { askToFree() }.disabled(model.isBusy)
            }
            KCard(padding: KSpace.x2) {
                KScrollView {
                    LazyVStack(spacing: 2) {
                        ForEach(model.discarded) { file in
                            HStack(spacing: KSpace.x2) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(file.title).font(KFont.ui(13, .medium)).lineLimit(1)
                                    Text("\(file.name), \(StorageText.size(file.size)), until \(Date(unixMilliseconds: file.until).formatted(date: .abbreviated, time: .omitted))")
                                        .font(KFont.ui(11)).foregroundStyle(theme.muted).lineLimit(1)
                                }
                                Spacer(minLength: KSpace.x2)
                                KButton("Put back", icon: .undo, size: .small) { Task { await model.restore(file) } }
                                    .disabled(model.isBusy)
                                    .accessibilityLabel("Put back \(file.name) of \(file.title)")
                            }
                            .padding(.horizontal, KSpace.x2)
                            .frame(height: 42)
                        }
                    }
                }
                .frame(height: min(CGFloat(model.discarded.count) * 44, 132))
            }
        }
    }

    private func ask(_ keep: MediaKeep) {
        confirm(KConfirmation(
            title: keep == .smaller ? "Keep smaller copies?" : "Keep only the text?",
            message: model.confirmation(of: keep),
            confirmTitle: keep == .smaller ? "Keep smaller copies" : "Keep only the text",
            isDestructive: true
        ) { [model] in Task { await model.apply(keep) } })
    }

    private func askToFree() {
        confirm(KConfirmation(
            title: "Free the room now?",
            message: "Every file on this list, and files you removed from notes, leave this space for good. They cannot be put back or undone. Your own files outside Knode are not touched.",
            confirmTitle: "Free now",
            isDestructive: true
        ) { [model] in Task { await model.free() } })
    }
}
