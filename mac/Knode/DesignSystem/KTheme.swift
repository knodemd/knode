import AppKit
import KnodeBrand
import SwiftUI

/// One set of colours for one appearance, as 24-bit RGB values.
struct KPalette: Equatable, Sendable {
    var bg: UInt32
    var panel: UInt32
    var line: UInt32
    var fg: UInt32
    var muted: UInt32
    /// The fill of text fields.
    var field: UInt32
    /// Icons, links and small text in the colour of the brand: always readable on `bg` and `panel`.
    var mark: UInt32
    /// Rings, selection markers and fills in the colour of the brand. Never small text.
    var glow: UInt32
    var accent: UInt32
    var onAccent: UInt32
    /// Destructive actions and errors only.
    var danger: UInt32

    /// The colours of knode.md (`src/index.css` of knodemd/web): everything on the violet side.
    static let dark = KPalette(bg: 0x17123A, panel: 0x231D57, line: 0x393278, fg: 0xECEEFF, muted: 0xB7B4E4, field: 0x1B1645,
                               mark: 0x818CF8, glow: 0x818CF8, accent: 0x818CF8, onAccent: 0x0B0B14, danger: 0xFF9B9B)
    static let light = KPalette(bg: 0xDBDFFF, panel: 0xEAECFF, line: 0xB3BBF5, fg: 0x17123A, muted: 0x453F7D, field: 0xF6F7FF,
                                mark: 0x4F46E5, glow: 0x4F46E5, accent: 0x4338CA, onAccent: 0xFFFFFF, danger: 0xA81B12)

    /// Ink: near black, for who wants the app out of the way.
    static let ink = KPalette(bg: 0x0B0B14, panel: 0x11111C, line: 0x24243B, fg: 0xF3F2EE, muted: 0xA3A2BA, field: 0x16162A,
                              mark: 0x818CF8, glow: 0x818CF8, accent: 0x818CF8, onAccent: 0x0B0B14, danger: 0xF87171)
    /// Paper. Indigo is never small text on paper, so the mark and the accent are ink.
    static let paper = KPalette(bg: 0xF3F2EE, panel: 0xFFFFFF, line: 0xDAD8E2, fg: 0x0B0B14, muted: 0x5E5D73, field: 0xFFFFFF,
                                mark: 0x0B0B14, glow: 0x818CF8, accent: 0x0B0B14, onAccent: 0xF3F2EE, danger: 0xB42318)
}

/// The colour tokens of the app for one appearance. Views read it from the environment
/// (`@Environment(\.kTheme)`), which `knodeTheme()` keeps in step with the colour scheme and the
/// colours chosen in Settings > Appearance.
struct KTheme: Equatable, Sendable {
    let scheme: ColorScheme
    let palette: KPalette

    var isDark: Bool { scheme == .dark }

    var bg: Color { Color(hex: palette.bg) }
    var panel: Color { Color(hex: palette.panel) }
    var line: Color { Color(hex: palette.line) }
    var fg: Color { Color(hex: palette.fg) }
    var muted: Color { Color(hex: palette.muted) }
    var accent: Color { Color(hex: palette.accent) }
    var onAccent: Color { Color(hex: palette.onAccent) }
    /// Icons, links and small text in the colour of the brand.
    var mark: Color { Color(hex: palette.mark) }
    /// Rings, markers and fills in the colour of the brand.
    var indigo: Color { Color(hex: palette.glow) }

    /// Text under the pointer: the mark, with an indigo underline where the mark is plain ink.
    var hover: Color { mark }
    var hoverUnderline: Bool { palette.mark == palette.fg }
    /// The fill of a selected row or a pressed control, under the indigo marker.
    var highlight: Color { indigo.opacity(isDark ? 0.16 : 0.14) }
    /// The fill of a row under the pointer.
    var hoverFill: Color { fg.opacity(isDark ? 0.06 : 0.05) }
    var field: Color { Color(hex: palette.field) }
    /// Text selection in editors and fields.
    var selection: Color { indigo.opacity(isDark ? 0.32 : 0.30) }
    var danger: Color { Color(hex: palette.danger) }
    var dangerFill: Color { danger.opacity(isDark ? 0.14 : 0.10) }

    static let dark = KTheme(scheme: .dark, palette: .dark)
    static let light = KTheme(scheme: .light, palette: .light)

    static func resolved(for scheme: ColorScheme, colors: KColors = .knode) -> KTheme {
        KTheme(scheme: scheme, palette: colors.palette(dark: scheme == .dark))
    }
}

/// Corner radii: cards 18, rows 10, buttons and fields 12, chips fully round.
enum KRadius {
    static let card: CGFloat = 18
    static let control: CGFloat = 12
    static let row: CGFloat = 10
    static let small: CGFloat = 8
    static let chip: CGFloat = 999
}

/// Spacing on a 4 pt grid.
enum KSpace {
    static let x1: CGFloat = 4
    static let x2: CGFloat = 8
    static let x3: CGFloat = 12
    static let x4: CGFloat = 16
    static let x5: CGFloat = 20
    static let x6: CGFloat = 24
    static let x8: CGFloat = 32
    static let x10: CGFloat = 40
}

/// Motion: short and eased out, and none at all with Reduce Motion.
enum KMotion {
    static let fast: Double = 0.12
    static let standard: Double = 0.18

    static func animation(_ duration: Double = standard, reduceMotion: Bool) -> Animation? {
        reduceMotion ? nil : .easeOut(duration: duration)
    }
}

/// Appearance-aware colours for AppKit views and places without the SwiftUI environment.
enum KColor {
    static func ns(_ token: KeyPath<KPalette, UInt32>) -> NSColor {
        NSColor(name: nil) { appearance in
            let dark = appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
            return NSColor(hex: KColors.current.palette(dark: dark)[keyPath: token])
        }
    }

    static var indigo: NSColor { ns(\.glow) }
    static var bg: Color { Color(nsColor: ns(\.bg)) }
    static var panel: Color { Color(nsColor: ns(\.panel)) }
    static var line: Color { Color(nsColor: ns(\.line)) }
    static var fg: Color { Color(nsColor: ns(\.fg)) }
    static var muted: Color { Color(nsColor: ns(\.muted)) }
    static var accent: Color { Color(nsColor: ns(\.accent)) }
}

extension Color {
    init(hex: UInt32, opacity: Double = 1) {
        self.init(.sRGB, red: Double((hex >> 16) & 0xFF) / 255, green: Double((hex >> 8) & 0xFF) / 255,
                  blue: Double(hex & 0xFF) / 255, opacity: opacity)
    }
}

extension NSColor {
    convenience init(hex: UInt32, alpha: CGFloat = 1) {
        self.init(srgbRed: CGFloat((hex >> 16) & 0xFF) / 255, green: CGFloat((hex >> 8) & 0xFF) / 255,
                  blue: CGFloat(hex & 0xFF) / 255, alpha: alpha)
    }
}

extension EnvironmentValues {
    @Entry var kTheme: KTheme = .dark
}

/// Puts the theme matching the colour scheme in the environment, with Geist as the text font,
/// the Knode colours as foreground and tint, and the background colour behind.
struct KThemeModifier: ViewModifier {
    @Environment(\.colorScheme) private var scheme
    @AppStorage(KColors.key) private var colors = KColors.knode
    var background: Bool

    func body(content: Content) -> some View {
        let theme = KTheme.resolved(for: scheme, colors: colors)
        content
            .environment(\.kTheme, theme)
            .font(KFont.ui(13))
            .foregroundStyle(theme.fg)
            .tint(theme.mark)
            .background { if background { theme.bg.ignoresSafeArea() } }
    }
}

extension View {
    /// The Knode theme for this view and everything in it. Apply it at the root of every window,
    /// sheet and floating panel.
    func knodeTheme(background: Bool = false) -> some View {
        modifier(KThemeModifier(background: background))
    }
}
