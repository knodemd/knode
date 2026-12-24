import SwiftUI

/// Storage, in Settings > Spaces: what the space takes, by kind and by source, its largest files
/// with Show and Remove, and its limits.
struct SpaceStorageSection: View {
    @Bindable var model: SpaceStorageModel
    @Environment(\.kOverlays) private var overlays
    @Environment(\.kTheme) private var theme
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        KSettingsSection(String(localized: "Storage")) {
            if let summary = model.summary {
                KSettingRow(String(localized: "Total"), detail: String(localized: "\(summary.nodes) nodes, \(summary.files) files. Sizes are computed on this Mac.")) {
                    Text(StorageText.size(summary.total)).font(KFont.ui(13, .semibold)).monospacedDigit()
                }
                if summary.over {
                    KErrorText(String(localized: "This space is past its size limit: imports ask first, and the Photos library adds nothing new until there is room."))
                }
                if let cloud = model.cloud { CloudStorageRow(cloud: cloud) }
                ForEach(model.kinds, id: \.name) { kind in
                    KHairline()
                    KSettingRow(kind.name) {
                        Text(StorageText.size(kind.size)).font(KFont.ui(12)).foregroundStyle(theme.muted).monospacedDigit()
                    }
                }
                if model.canChooseMedia {
                    KHairline()
                    KSettingRow(String(localized: "Photos, videos and audio"), detail: String(localized: "Keep the originals, smaller copies, or only the text read in them. What you do not keep can be put back for 30 days.")) {
                        KButton(String(localized: "Choose…"), icon: .image, size: .small) { overlays?.keepingMedia = model.mediaModel() }
                    }
                }
                if !summary.sources.isEmpty {
                    KHairline()
                    KSettingRow(String(localized: "Added by"), detail: summary.sources.prefix(4).map { "\(StorageText.actor($0.actor)): \(StorageText.size($0.size))" }.joined(separator: ", ")) { EmptyView() }
                }
                KHairline()
                KSettingRow(String(localized: "Warn past"), detail: String(localized: "Imports ask first and the Photos library holds back once the space is larger.")) {
                    KDropdown(selection: Binding(get: { summary.limits.warnAt }, set: { value in Task { await model.setWarnAt(value) } }),
                              options: Self.warnOptions(current: summary.limits.warnAt))
                        .frame(width: 140)
                }
                if !summary.largest.isEmpty {
                    KHairline()
                    KSectionLabel(String(localized: "Largest files"))
                    ForEach(summary.largest) { file in
                        StorageFileRow(file: file, canRemove: model.canRemove,
                                       show: { Task { await model.show(file); openWindow(id: "main") } },
                                       remove: { confirmRemove(file) })
                    }
                }
            } else if model.isBusy {
                HStack { Spacer(); KSpinner(); Spacer() }.padding(KSpace.x2)
            }
            if let error = model.errorMessage { KErrorText(error) }
        }
        .disabled(model.isBusy && model.summary != nil)
        .task(id: model.spaceID) { await model.load() }
    }

    static func warnOptions(current: Int64) -> [KOption<Int64>] {
        let choices = SpaceStorageModel.warnChoices.contains(current) ? SpaceStorageModel.warnChoices : (SpaceStorageModel.warnChoices + [current]).sorted()
        return choices.map { KOption($0, $0 == 0 ? String(localized: "Never") : StorageText.size($0)) }
    }

    private func confirmRemove(_ file: StorageFile) {
        overlays?.confirmation = KConfirmation(
            title: String(localized: "Remove \(file.name)?"),
            message: String(localized: "\(file.title) keeps its text, such as what was read or transcribed. Undo in the history brings the file back until you free the room."),
            confirmTitle: String(localized: "Remove file"),
            isDestructive: true
        ) { [model] in Task { await model.remove(file) } }
    }
}

/// What the space takes on its server, and what is left there.
struct CloudStorageRow: View {
    let cloud: CloudStorage
    @Environment(\.kTheme) private var theme

    var body: some View {
        KHairline()
        KSettingRow(String(localized: "On \(URL(string: cloud.server)?.host() ?? cloud.server)"), detail: detail) {
            Text(StorageText.size(cloud.space)).font(KFont.ui(13, .semibold)).monospacedDigit()
        }
        if cloud.left == 0 {
            KErrorText(String(localized: "There is no room left there: what is new stays on this Mac."))
        } else if cloud.almostFull {
            KErrorText(String(localized: "It is almost full there. When it is, what is new stays on this Mac."))
        }
    }

    private var detail: String {
        guard let limit = cloud.limit else { return String(localized: "Encrypted. That server sets you no limit.") }
        let (used, most) = (StorageText.size(cloud.used), StorageText.size(limit))
        return cloud.countsForYou
            ? String(localized: "Encrypted. All your spaces and links there use \(used) of \(most).")
            : String(localized: "Encrypted. You sent \(used) of the \(most) you may add to this space.")
    }
}

private struct StorageFileRow: View {
    let file: StorageFile
    let canRemove: Bool
    let show: () -> Void
    let remove: () -> Void
    @Environment(\.kTheme) private var theme

    var body: some View {
        HStack(spacing: KSpace.x2) {
            VStack(alignment: .leading, spacing: 2) {
                Text(file.name).font(KFont.ui(12, .semibold)).lineLimit(1)
                Text("\(file.title), \(StorageText.size(file.size)), \(StorageText.actor(file.addedBy))")
                    .font(KFont.ui(11)).foregroundStyle(theme.muted).lineLimit(1)
            }
            Spacer(minLength: KSpace.x2)
            KButton(String(localized: "Show"), icon: .show, size: .small, action: show)
            if canRemove {
                KButton(String(localized: "Remove"), icon: .delete, kind: .destructive, size: .small, action: remove)
            }
        }
        .padding(.horizontal, KSpace.x1)
        .padding(.vertical, 4)
    }
}
