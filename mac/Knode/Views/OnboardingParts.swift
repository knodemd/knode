import SwiftUI

/// The folders to bring into one space: any number, wherever they are.
struct SourceFoldersField: View {
    @Binding var sources: [URL]
    var empty: String
    var title: String
    var message: String
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            if sources.isEmpty {
                KExplanation(empty)
            }
            ForEach(sources, id: \.self) { source in
                HStack(spacing: KSpace.x2) {
                    KIcon(.folder, size: .sm, color: theme.muted)
                    Text(source.path(percentEncoded: false)).font(KFont.mono(12)).lineLimit(1).truncationMode(.middle)
                    Spacer(minLength: KSpace.x2)
                    KIconButton(.close, title: String(localized: "Leave \(source.lastPathComponent) out"), size: .small) { sources.removeAll { $0 == source } }
                }
            }
            KButton(sources.isEmpty ? String(localized: "Choose folder") : String(localized: "Add another folder"), icon: sources.isEmpty ? .folder : .add, size: .small) {
                guard let folder = SpacePanels.chooseFolder(title: title, message: message) else { return }
                sources = ImportPlan.adding(folder, to: sources)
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
            Text("Where each project goes").font(KFont.ui(13))
            KExplanation(String(localized: "The notes of every project go to \u{201C}\(spaceName)\u{201D}. This does not change where new conversations go: that depends on the project folders of each space."))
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
            KExplanation(String(localized: "No other project folder overlaps this one: its conversations go to \u{201C}\(spaceName)\u{201D} only."))
        case .success(let found):
            VStack(alignment: .leading, spacing: KSpace.x2) {
                KExplanation(String(localized: "Once added:"))
                ForEach(found, id: \.self) { KWarningText($0.text) }
            }
        }
    }
}
