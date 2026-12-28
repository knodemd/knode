import KnodeBrand
import SwiftUI

// MARK: - Search in the window

extension SearchMode {
    /// The Knode icon of the mode.
    var glyph: KGlyph {
        switch self {
        case .hybrid: .search
        case .words: .text
        case .meaning: .knode
        }
    }
}

/// The choice next to the search field: search by words and meaning, by words, or by meaning.
struct SearchModeMenu: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        KDropdown(selection: $model.searchMode,
                  options: SearchMode.allCases.map { KOption($0, $0.title, icon: $0.glyph) },
                  size: .small)
            .fixedSize()
            .kTooltip(String(localized: "Search by \(model.searchMode.title.lowercased()): \(model.searchMode.explanation)"))
            .accessibilityLabel("Search by")
            .disabled(model.selectedSpace == nil)
    }
}

/// Why the search ran by words, or that some notes were found by words only, as the store said.
struct SearchNoteBanner: View {
    let note: String
    @Environment(\.kTheme) private var theme

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: KSpace.x2) {
            KIcon(.info, size: .xs, color: theme.muted).alignmentGuide(.firstTextBaseline) { $0[.bottom] - 1 }
            Text(note).font(KFont.ui(12)).foregroundStyle(theme.muted)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, KSpace.x3)
        .padding(.vertical, KSpace.x2)
        .background(RoundedRectangle(cornerRadius: KRadius.row, style: .continuous).fill(theme.hoverFill))
        .padding(.horizontal, KSpace.x2)
        .padding(.vertical, KSpace.x1)
    }
}

/// One search result: the title, the snippet with the words found in indigo, and how it was found.
struct SearchResultRow: View {
    let hit: SearchHit
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                if hit.summary.kind == NodeKind.canvas {
                    KIcon(.canvas, size: .xs, color: theme.mark)
                }
                Text(hit.summary.title.isEmpty ? String(localized: "Untitled") : hit.summary.title)
                    .font(KFont.ui(13, .semibold))
                    .foregroundStyle(theme.fg)
                    .lineLimit(1)
            }
            if !hit.snippet.isEmpty {
                Text(Self.snippet(hit.snippetRuns, theme: theme))
                    .font(KFont.ui(12))
                    .foregroundStyle(theme.muted)
                    .lineLimit(3)
            }
            HStack(spacing: 6) {
                if let rank = hit.wordRank {
                    MatchBadge(title: String(localized: "Words"), rank: rank, glyph: SearchMode.words.glyph)
                        .kTooltip(String(localized: "Found by words: place \(rank) among the notes with the words you typed"))
                }
                if let rank = hit.meaningRank {
                    MatchBadge(title: String(localized: "Meaning"), rank: rank, glyph: SearchMode.meaning.glyph)
                        .kTooltip(String(localized: "Found by meaning: place \(rank) among the notes nearest to what you typed"))
                }
                Spacer(minLength: 4)
                Text(hit.summary.updatedAt, format: .relative(presentation: .named))
                    .kLineStyle(10)
                    .foregroundStyle(theme.muted)
                    .lineLimit(1)
                    .layoutPriority(-1)
            }
        }
        .padding(.vertical, 2)
    }

    /// The snippet with each match marked: in the colour of the brand, or ink on an indigo wash where
    /// the mark is plain ink.
    static func snippet(_ runs: [(text: String, bold: Bool)], theme: KTheme) -> AttributedString {
        var text = AttributedString()
        for run in runs {
            var part = AttributedString(run.text.replacing("\n", with: " "))
            if run.bold {
                part.font = KFont.ui(12, .semibold)
                if !theme.hoverUnderline {
                    part.foregroundColor = theme.mark
                } else {
                    part.foregroundColor = theme.fg
                    part.backgroundColor = theme.indigo.opacity(0.22)
                }
            }
            text += part
        }
        return text
    }
}

/// How a note was found, and its place in that list.
struct MatchBadge: View {
    let title: String
    let rank: Int
    let glyph: KGlyph

    var body: some View {
        KChip("\(title) \(rank)", icon: glyph, kind: .accent)
            .fixedSize()
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("\(title), place \(rank)")
    }
}

// MARK: - Settings

/// Settings > Search: search by meaning on or off, the search model and how far each open space
/// is indexed.
struct SearchSettingsView: View {
    @Environment(SearchIndexModel.self) private var index

    var body: some View {
        KSettingsPane {
            KSettingsSection(SettingsTab.search.title) {
                MeaningExample(isOn: index.isEnabled)
                KHairline()
                KSettingToggle(String(localized: "Search by meaning"),
                               detail: String(localized: "It runs on this Mac. The first time, it downloads 490 MB, once."), symbol: .glyph(SearchMode.meaning.glyph),
                               isOn: Binding(get: { index.isEnabled }, set: { on in Task { await index.setEnabled(on) } }))
                    .disabled(index.isBusy)
            }
            switch index.state {
            case .loading:
                HStack(spacing: KSpace.x2) { KSpinner(); KExplanation(String(localized: "Asking Knode Service")) }
            case .serviceStopped:
                SearchServiceStoppedNotice()
            case .loaded:
                if let status = index.status {
                    SearchIndexSections(status: status)
                }
            }
            if let error = index.errorMessage {
                KErrorText(error)
            }
        }
        .task { await index.watch() }
    }
}

/// What search by meaning adds, as one search and what it finds.
private struct MeaningExample: View {
    var isOn: Bool
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            HStack(spacing: KSpace.x2) {
                KIcon(.search, size: .sm, color: theme.mark)
                Text("where do we eat").font(KFont.ui(14)).foregroundStyle(theme.fg)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, KSpace.x3)
            .frame(height: 36)
            .background(RoundedRectangle(cornerRadius: KRadius.row, style: .continuous).fill(theme.field))
            .overlay(RoundedRectangle(cornerRadius: KRadius.row, style: .continuous).strokeBorder(theme.line))
            found(String(localized: "Where we eat in Lisbon"), String(localized: "Same words"), isShown: true)
            found(String(localized: "Dinner by the river, Friday at nine"), String(localized: "Same meaning"), isShown: isOn)
        }
        .accessibilityElement(children: .combine)
    }

    private func found(_ title: String, _ why: String, isShown: Bool) -> some View {
        HStack(spacing: KSpace.x3) {
            KTile(.note, size: 26)
            Text(title).font(KFont.ui(13, .medium)).foregroundStyle(theme.fg).strikethrough(!isShown, color: theme.muted)
            Spacer(minLength: KSpace.x2)
            KChip(isShown ? why : String(localized: "Not found"), kind: isShown ? .accent : .neutral)
        }
        .padding(.horizontal, KSpace.x2)
        .opacity(isShown ? 1 : 0.5)
    }
}

/// The model and the open spaces, while Knode Service runs.
struct SearchIndexSections: View {
    @Environment(SearchIndexModel.self) private var index
    @Environment(\.kTheme) private var theme
    let status: IndexStatus

    var body: some View {
        KSettingsSection(String(localized: "Search model")) {
            HStack(spacing: KSpace.x2) {
                KIcon(status.isActive ? SearchMode.meaning.glyph : SearchMode.words.glyph, size: .sm,
                      color: status.isActive ? (theme.mark) : theme.muted)
                Text(status.summary).font(KFont.ui(13, .medium)).fixedSize(horizontal: false, vertical: true)
            }
            if status.isActive {
                KHairline()
                KSettingRow(String(localized: "Model")) { Text(status.model.name).font(KFont.mono(12)).foregroundStyle(theme.muted) }
                VStack(alignment: .leading, spacing: KSpace.x2) {
                    KSettingRow(String(localized: "State")) {
                        Text(status.model.summary).font(KFont.ui(12)).foregroundStyle(theme.muted)
                            .multilineTextAlignment(.trailing)
                    }
                    if let progress = status.model.progress {
                        KProgress(value: progress).accessibilityLabel("Search model download")
                    }
                }
                if let paused = status.paused {
                    KSettingRow(String(localized: "Paused")) {
                        Text(paused.prefix(1).uppercased() + paused.dropFirst()).font(KFont.ui(12)).foregroundStyle(theme.muted)
                    }
                }
            }
        }
        if status.isActive {
            KSettingsSection(String(localized: "Open spaces")) {
                KButton(String(localized: "Index now"), icon: .refresh, size: .small) { Task { await index.indexNow() } }
                    .disabled(index.isBusy)
                    .kTooltip(String(localized: "Index every open space now, even on battery, and try a failed download again"))
            } content: {
                if status.spaces.isEmpty {
                    KExplanation(String(localized: "No spaces open in Knode Service."))
                }
                ForEach(Array(status.spaces.enumerated()), id: \.element.id) { offset, space in
                    if offset > 0 { KHairline() }
                    SpaceIndexRow(space: space)
                }
                KHairline()
                KExplanation(String(localized: "It works in the background, and waits while on battery."))
            }
        }
    }
}

/// How far one open space is indexed.
struct SpaceIndexRow: View {
    let space: IndexStatus.SpaceIndex

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            KSettingRow(space.name, detail: space.summary, symbol: .glyph(.knode)) {
                if space.indexing { KSpinner(size: 12) }
            }
            if space.waiting > 0, space.nodes > 0 {
                KProgress(value: Double(space.indexed) / Double(space.nodes))
                    .accessibilityLabel("\(space.name) indexed")
            }
        }
        .kTooltip(space.space)
    }
}

/// Search by meaning needs Knode Service.
struct SearchServiceStoppedNotice: View {
    @Environment(SearchIndexModel.self) private var index

    var body: some View {
        KBanner(.warning, title: String(localized: "Knode Service is not running"),
                message: String(localized: "Until it starts, search is by words."), actions: {
            KButton(String(localized: "Start"), icon: .play, kind: .primary, size: .small) {
                Task { await index.startServiceAndLoad() }
            }
            .disabled(index.isBusy)
        })
    }
}

// MARK: - Menu bar

/// Search by meaning in the menu bar panel: the model, each open space, on or off, and Index Now.
struct SearchIndexMenu: View {
    let status: IndexStatus
    let index: SearchIndexModel
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            KSectionLabel(SettingsTab.search.title) {
                KButton(String(localized: "Index now"), icon: .refresh, kind: .ghost, size: .small) { Task { await index.indexNow() } }
                    .disabled(index.isBusy || !status.isActive)
            }
            VStack(alignment: .leading, spacing: KSpace.x2) {
                KExplanation(status.summary)
                if status.isActive {
                    Text("Model: \(status.model.summary)").font(KFont.ui(12)).foregroundStyle(theme.muted)
                    if let progress = status.model.progress { KProgress(value: progress) }
                    ForEach(status.spaces) { space in
                        VStack(alignment: .leading, spacing: 4) {
                            HStack(spacing: KSpace.x2) {
                                Text(space.name).font(KFont.ui(12, .medium)).lineLimit(1)
                                Spacer(minLength: KSpace.x2)
                                Text(space.summary).font(KFont.ui(11)).foregroundStyle(theme.muted).lineLimit(1)
                            }
                            if space.waiting > 0, space.nodes > 0 {
                                KProgress(value: Double(space.indexed) / Double(space.nodes))
                            }
                        }
                    }
                }
                KToggle(String(localized: "Search by meaning"), isOn: Binding(
                    get: { index.isEnabled },
                    set: { on in Task { await index.setEnabled(on) } }
                ))
                .font(KFont.ui(13))
                .disabled(index.isBusy || !status.available)
            }
            .padding(.horizontal, KSpace.x1)
        }
        .onAppear { index.refreshEnabled() }
    }
}
