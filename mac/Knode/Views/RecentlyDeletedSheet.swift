import SwiftUI

/// Recently Deleted of a space, as a sheet: from the Space menu, the space's context menu and the
/// notice of a note erased on another device.
struct RecentlyDeletedSheet: View {
    @Environment(AppModel.self) private var model
    let url: URL
    let close: () -> Void
    @State private var deleted: RecentlyDeletedModel?
    @State private var failed = false

    var body: some View {
        KSheetSurface(width: 600) {
            KSheetTitle(kicker: name, title: String(localized: "Recently Deleted"),
                        message: syncs ? String(localized: "They stay here until you bring them back or erase them. One erased on another device goes after 30 days.") : String(localized: "They stay here until you bring them back or erase them."),
                        close: close)
            if let deleted {
                RecentlyDeletedList(deleted: deleted, canWrite: !model.isReadOnly, syncs: syncs)
            } else {
                KCard(padding: 0) {
                    if failed { KEmptyState(icon: .warning, title: String(localized: "This space could not be opened"), message: nil).frame(height: 200) } else { Color.clear.frame(height: 200) }
                }
            }
            HStack {
                Spacer()
                KButton(String(localized: "Done"), icon: .done, kind: .primary, action: close).keyboardShortcut(.defaultAction)
            }
        }
        .knodeTheme()
        .task {
            deleted = await model.recentlyDeleted(at: url)
            failed = deleted == nil
        }
    }

    private var name: String { model.sidebarSpaces.first { $0.url == url }?.name ?? url.deletingPathExtension().lastPathComponent }
    private var syncs: Bool { model.sync?.entry(for: url).map { !$0.isGone } ?? false }
}

struct RecentlyDeletedList: View {
    let deleted: RecentlyDeletedModel
    let canWrite: Bool
    /// The space goes to other devices.
    let syncs: Bool
    @Environment(\.kOverlays) private var overlays
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x3) {
            if deleted.notes.isEmpty {
                KCard(padding: 0) {
                    KEmptyState(icon: .delete, title: String(localized: "Nothing deleted"), message: String(localized: "Notes you delete wait here, and you can bring them back."))
                        .frame(height: 200)
                }
            } else {
                KCard(padding: KSpace.x2) {
                    KScrollView {
                        VStack(spacing: 2) { ForEach(deleted.notes) { row($0) } }
                    }
                    .frame(minHeight: 160, maxHeight: 360)
                }
                .disabled(deleted.isWorking)
            }
            if let message = deleted.errorMessage { KErrorText(message) }
        }
    }

    @ViewBuilder private func row(_ note: RecentlyDeletedNote) -> some View {
        KRow {
            VStack(alignment: .leading, spacing: 2) {
                Text(title(note)).font(KFont.ui(13, .semibold)).lineLimit(1)
                Text(Self.when(note)).font(KFont.ui(12)).foregroundStyle(theme.muted).fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            KIconButton(.show, title: String(localized: "Read it"), isActive: deleted.reading == note.id, size: .small) { Task { await deleted.read(note) } }
            if canWrite {
                KButton(String(localized: "Bring back"), icon: .undo, size: .small) { Task { await deleted.bringBack(note) } }
            }
            if note.mayErase {
                KIconButton(.delete, title: String(localized: "Erase for good…"), size: .small) { overlays?.confirmation = confirmation(note) }
            }
        }
        if deleted.reading == note.id {
            Text(deleted.text.isEmpty ? String(localized: "This note has no text.") : deleted.text)
                .font(KFont.ui(13))
                .foregroundStyle(deleted.text.isEmpty ? theme.muted : theme.fg)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, KSpace.x3)
                .padding(.vertical, KSpace.x2)
        }
    }

    private func title(_ note: RecentlyDeletedNote) -> String { note.title.isEmpty ? String(localized: "Untitled") : note.title }

    /// When it was deleted and, if it goes by itself, until when it is here.
    static func when(_ note: RecentlyDeletedNote) -> String {
        guard let until = note.until else {
            return String(localized: "Deleted on \(note.deletedAt.formatted(date: .abbreviated, time: .shortened))")
        }
        return String(localized: "Erased on another device. Your copy is here until \(until.formatted(date: .abbreviated, time: .omitted)).")
    }

    private func confirmation(_ note: RecentlyDeletedNote) -> KConfirmation {
        KConfirmation(
            title: String(localized: "Erase “\(title(note))” for good?"),
            message: Self.consequences(of: note, syncs: syncs),
            confirmTitle: String(localized: "Erase for good"),
            isDestructive: true,
            confirmIcon: .delete
        ) {
            Task { await deleted.erase(note) }
        }
    }

    /// What erasing a note does, here and on the other devices.
    static func consequences(of note: RecentlyDeletedNote, syncs: Bool) -> String {
        syncs && note.until == nil
            ? String(localized: "Its text, its earlier versions and its files go from this Mac now. On your other devices, and on those of the people in this space, it moves to Recently Deleted for 30 days. An encrypted copy stays on the server or in the shared folder: whoever is in this space, also someone you invite later, could recover it with other software. This can't be undone.")
            : String(localized: "Its text, its earlier versions and its files go from this Mac now. This can't be undone.")
    }
}
