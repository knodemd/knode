import SwiftUI

/// The folders to bring into one space: any number, wherever they are, chosen or dropped.
struct SourceFoldersField: View {
    @Binding var sources: [URL]
    var title: String
    var message: String
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            ForEach(sources, id: \.self) { source in
                HStack(spacing: KSpace.x3) {
                    KTile(.folder, size: 28)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(source.lastPathComponent).font(KFont.ui(13, .semibold)).lineLimit(1)
                        Text(source.path(percentEncoded: false)).font(KFont.mono(11)).foregroundStyle(theme.muted).lineLimit(1).truncationMode(.middle)
                    }
                    Spacer(minLength: KSpace.x2)
                    KIconButton(.close, title: String(localized: "Leave \(source.lastPathComponent) out"), size: .small) { sources.removeAll { $0 == source } }
                }
                .padding(KSpace.x2)
                .background(RoundedRectangle(cornerRadius: KRadius.row, style: .continuous).fill(theme.hoverFill))
            }
            KDropZone(title: sources.isEmpty ? String(localized: "Drop a folder here, or choose one") : String(localized: "Add another folder"),
                      detail: String(localized: "Knode reads a copy. Your files never change."), isCompact: !sources.isEmpty) {
                guard let folder = SpacePanels.chooseFolder(title: title, message: message) else { return }
                sources = ImportPlan.adding(folder, to: sources)
            } drop: { folders in
                for folder in folders { sources = ImportPlan.adding(folder, to: sources) }
            }
        }
    }
}

/// Where each project of a plan goes: the notes to the new space, and the conversations held in
/// its folder to the spaces that already have it.
struct ProjectDestinationsView: View {
    var destinations: [ProjectDestination]
    var spaceName: String

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            KExplanation(String(localized: "All the notes go to \u{201C}\(spaceName)\u{201D}. New chats keep going where they go today."))
            ForEach(destinations) { destination in
                VStack(alignment: .leading, spacing: 2) {
                    HStack(alignment: .firstTextBaseline, spacing: KSpace.x2) {
                        Text(destination.project).font(KFont.ui(12, .medium))
                        Text(destination.folder).font(KFont.mono(11)).lineLimit(1).truncationMode(.middle)
                    }
                    if destination.isAmbiguous {
                        KWarningText(destination.text)
                    } else {
                        KExplanation(destination.text)
                    }
                }
            }
        }
    }
}

/// The text Knode adds to an agent's instruction file, before and after installing it.
struct InstructionsPreviewView: View {
    var preview: InstructionsPreview
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            Text(preview.file).font(KFont.mono(12)).textSelection(.enabled).lineLimit(1).truncationMode(.middle)
            KExplanation(preview.change)
            ScrollView {
                Text(preview.block.trimmingCharacters(in: .whitespacesAndNewlines))
                    .font(KFont.mono(11))
                    .foregroundStyle(theme.fg)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(KSpace.x3)
            }
            .frame(height: 150)
            .background(RoundedRectangle(cornerRadius: KRadius.row, style: .continuous).fill(theme.bg))
            .overlay(RoundedRectangle(cornerRadius: KRadius.row, style: .continuous).strokeBorder(theme.line))
            KExplanation(preview.loading)
        }
    }
}

/// What adding a folder would overlap: checked, nothing found, or each overlap.
struct FolderOverlapsView: View {
    /// `nil` while they are looked for.
    var overlaps: Result<[FolderOverlap], any Error>?
    var spaceName: String

    var body: some View {
        switch overlaps {
        case nil:
            HStack(spacing: KSpace.x2) { KSpinner(); KExplanation(String(localized: "Looking at the folders of your other spaces")) }
        case .failure:
            KWarningText(String(localized: "Could not check whether another space has this folder."))
        case .success(let found) where found.isEmpty:
            KPoints([.init(.done, String(localized: "Its chats go to \(spaceName) only"))])
        case .success(let found):
            VStack(alignment: .leading, spacing: KSpace.x2) {
                KExplanation(String(localized: "Once added:"))
                ForEach(found, id: \.self) { KWarningText($0.text) }
            }
        }
    }
}
