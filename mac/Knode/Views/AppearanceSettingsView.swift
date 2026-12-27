import KnodeBrand
import SwiftUI

/// Settings > Appearance: light or dark, the palette, and how notes read.
struct AppearanceSettingsView: View {
    @AppStorage(KAppearance.key) private var appearance = KAppearance.system
    @AppStorage(KColors.key) private var colors = KColors.knode
    @AppStorage("editorLayout") private var layout = EditorLayout.split
    @AppStorage(NoteText.sizeKey) private var size = NoteText.standard
    @AppStorage(NoteWidth.key) private var width = NoteWidth.comfortable

    var body: some View {
        KSettingsPane {
            KSettingsSection(String(localized: "Colors")) {
                KSettingRow(String(localized: "Light or dark")) {
                    KSegmented(selection: $appearance, options: KAppearance.allCases.map { KOption($0, $0.title) }).fixedSize()
                }
                KHairline()
                KSettingText(title: String(localized: "Palette")).settingsTarget(String(localized: "Palette"))
                HStack(spacing: KSpace.x3) {
                    ForEach(KColors.allCases) { choice in
                        PaletteCard(colors: choice, appearance: appearance, isSelected: choice == colors) { colors = choice }
                    }
                }
            }

            KSettingsSection(String(localized: "Notes")) {
                KSettingRow(String(localized: "Open notes in"), detail: String(localized: "The buttons above a note change it too.")) {
                    KSettingReset(isChanged: layout != .split) { layout = .split }
                    KSegmented(selection: $layout, options: EditorLayout.allCases.map { KOption($0, $0.title, icon: $0.glyph) }).fixedSize()
                }
                KHairline()
                KSettingRow(String(localized: "Text size"), detail: String(localized: "Of notes. The rest of Knode stays as it is.")) {
                    KSettingReset(isChanged: size != NoteText.standard) { size = NoteText.standard }
                    TextSizeStepper(size: $size)
                }
                KHairline()
                KSettingRow(String(localized: "Text width"), detail: String(localized: "How long a line runs before it breaks.")) {
                    KSettingReset(isChanged: width != .comfortable) { width = .comfortable }
                    KSegmented(selection: $width, options: NoteWidth.allCases.map { KOption($0, $0.title) }).fixedSize()
                }
                KHairline()
                NoteSample(size: size)
            }
        }
        .onChange(of: appearance) { appearance.apply() }
        .onChange(of: colors) { KColors.redraw() }
    }
}

/// Back to what the setting was, shown only while it is something else.
struct KSettingReset: View {
    var isChanged: Bool
    var action: () -> Void

    var body: some View {
        KIconButton(.undo, title: String(localized: "Back to the default"), size: .small, action: action)
            .opacity(isChanged ? 1 : 0)
            .disabled(!isChanged)
            .accessibilityHidden(!isChanged)
    }
}

/// Smaller, the size in points, bigger.
private struct TextSizeStepper: View {
    @Binding var size: Double
    @Environment(\.kTheme) private var theme

    var body: some View {
        HStack(spacing: KSpace.x1) {
            step(-1, "A", 11, String(localized: "Smaller text"))
            Text("\(Int(size))").font(KFont.mono(12, .medium)).foregroundStyle(theme.fg).frame(width: 26)
                .accessibilityLabel("\(Int(size)) points")
            step(1, "A", 16, String(localized: "Bigger text"))
        }
        .padding(3)
        .overlay(RoundedRectangle(cornerRadius: KRadius.row, style: .continuous).strokeBorder(theme.line))
    }

    private func step(_ step: Int, _ letter: String, _ points: CGFloat, _ title: String) -> some View {
        let next = NoteText.step(from: size, by: step)
        return Button { size = next } label: { Text(verbatim: letter).font(KFont.ui(points, .semibold)) }
            .buttonStyle(KIconButtonStyle(size: .small))
            .disabled(next == size)
            .accessibilityLabel(title)
            .kTooltip(title)
    }
}

/// A few lines of a note at the size chosen.
private struct NoteSample: View {
    var size: Double
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            Text("Dinner with Grace").font(KFont.ui(size * 1.33, .semibold)).foregroundStyle(theme.fg)
            Text("Friday at nine, four of us, at the place by the river. Alan doesn’t eat fish.")
                .font(KFont.ui(size)).foregroundStyle(theme.fg.opacity(0.9)).lineSpacing(6)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(KSpace.x4)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: KRadius.control, style: .continuous).fill(theme.bg))
        .accessibilityHidden(true)
    }
}

/// A palette, drawn as a small window of the app in its own colours.
private struct PaletteCard: View {
    var colors: KColors
    var appearance: KAppearance
    var isSelected: Bool
    var action: () -> Void
    @Environment(\.kTheme) private var theme
    @State private var hovering = false

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: KRadius.control, style: .continuous)
        Button(action: action) {
            VStack(alignment: .leading, spacing: KSpace.x3) {
                HStack(spacing: 0) {
                    // Matching the Mac shows both, as both will be seen.
                    if appearance != .dark { window(colors.palette(dark: false)) }
                    if appearance != .light { window(colors.palette(dark: true)) }
                }
                .frame(height: 92)
                .clipShape(RoundedRectangle(cornerRadius: KRadius.small, style: .continuous))
                HStack(alignment: .firstTextBaseline, spacing: KSpace.x2) {
                    VStack(alignment: .leading, spacing: 1) {
                        Text(colors.title).font(KFont.ui(13, .semibold)).foregroundStyle(theme.fg)
                        Text(colors.detail).font(KFont.ui(12)).foregroundStyle(theme.muted)
                    }
                    Spacer(minLength: 0)
                    if isSelected { KIcon(.done, size: .sm, color: theme.mark) }
                }
            }
            .padding(KSpace.x3)
            .background(shape.fill(isSelected ? theme.highlight : hovering ? theme.hoverFill : .clear))
            .overlay(shape.strokeBorder(isSelected ? theme.indigo : theme.line, lineWidth: isSelected ? 1.5 : 1))
        }
        .buttonStyle(KPlainButtonStyle())
        .onHover { hovering = $0 }
        .accessibilityLabel(colors.title)
        .accessibilityHint(colors.detail)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }

    private func window(_ palette: KPalette) -> some View {
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 5) {
                KnodeMark().foregroundStyle(Color(hex: palette.mark)).frame(height: 7)
                bar(palette.glow, 0.22, height: 11)
                bar(palette.muted, 0.35)
                bar(palette.muted, 0.35)
                Spacer(minLength: 0)
            }
            .padding(7)
            .frame(width: 38)
            .background(Color(hex: palette.panel))
            VStack(alignment: .leading, spacing: 6) {
                bar(palette.fg, 1, height: 6).padding(.trailing, 14)
                bar(palette.muted, 0.7)
                bar(palette.muted, 0.7).padding(.trailing, 6)
                Spacer(minLength: 0)
                RoundedRectangle(cornerRadius: 4).fill(Color(hex: palette.accent)).frame(maxWidth: 30, maxHeight: 12)
            }
            .padding(9)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color(hex: palette.bg))
        }
    }

    private func bar(_ color: UInt32, _ opacity: Double, height: CGFloat = 4) -> some View {
        RoundedRectangle(cornerRadius: height / 2.4).fill(Color(hex: color, opacity: opacity)).frame(height: height)
    }
}
