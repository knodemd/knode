import SwiftUI

/// Creates the first space, in Connect your agents while there is none: a name and a button.
struct FirstSpaceField: View {
    /// Told where the new space is.
    let created: (URL) -> Void
    @Environment(AppModel.self) private var model
    @State private var name = String(localized: "Memory", comment: "The suggested name of the first space")
    @State private var isBusy = false

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            Text("First, name your space").font(KFont.ui(13, .semibold))
            KExplanation(String(localized: "The file where you and your AIs keep everything. You can add more later."))
            HStack(spacing: KSpace.x2) {
                KTextField(String(localized: "Space name"), text: $name) { create() }
                KButton(String(localized: "Create space"), icon: .add, kind: .primary, action: create)
                    .disabled(isBusy || name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
    }

    private func create() {
        guard !isBusy else { return }
        isBusy = true
        Task {
            if let url = await model.createFirstSpace(named: name) { created(url) }
            isBusy = false
        }
    }
}

/// The Obsidian vaults on this Mac, to add to the folders to bring in with one click.
struct FoundVaultsView: View {
    @Binding var sources: [URL]
    let run: @MainActor ([String]) async throws -> String
    @State private var found: [FoundNotes] = []
    @Environment(\.kTheme) private var theme

    var body: some View {
        // The last ones opened; the rest are a folder like any other.
        let vaults = FoundNotes.vaults(found, notIn: sources).prefix(3)
        HStack(spacing: KSpace.x2) {
            if !vaults.isEmpty {
                Text("Found in Obsidian").font(KFont.ui(12)).foregroundStyle(theme.muted).fixedSize()
            }
            ForEach(vaults) { vault in
                KButton(vault.name, icon: .add, size: .small) { sources = ImportPlan.adding(vault.url, to: sources) }
                    .lineLimit(1)
                    .accessibilityLabel(String(localized: "Add \(vault.name)"))
                    .kTooltip(vault.path)
            }
        }
        // Nothing found, or a knode that cannot look, offers nothing: the folder can be chosen.
        .task { found = (try? FoundNotes.decodeList(await run(FoundNotes.arguments))) ?? [] }
    }
}

/// Claude Code's memory, when this Mac has some, to bring into a space.
struct FoundMemoryRow: View {
    let space: URL
    @Environment(\.runKnode) private var run
    @State private var memory: FoundNotes?
    @State private var isBusy = false
    @State private var result: Result<MemoryImport, any Error>?

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            if let memory {
                KSettingRow(String(localized: "Claude Code's memory"),
                            detail: String(localized: "\(memory.notes ?? 0) notes, found on this Mac."), symbol: .agent("claude-code")) {
                    if isBusy {
                        KSpinner()
                    } else {
                        KButton(String(localized: "Import"), icon: .import, size: .small) { Task { await bringIn() } }
                    }
                }
            }
            switch result {
            case nil: EmptyView()
            case .success(let done): KExplanation(done.text)
            case .failure(let error): KErrorText(KnodeOutput.message(error))
            }
        }
        .task { memory = (try? FoundNotes.decodeList(await run(FoundNotes.arguments))).flatMap(FoundNotes.memory) }
        .onChange(of: space) { result = nil }
    }

    private func bringIn() async {
        isBusy = true
        defer { isBusy = false }
        do {
            result = .success(try MemoryImport.decode(await run(MemoryImport.arguments(into: space))))
        } catch {
            result = .failure(error)
        }
    }
}
