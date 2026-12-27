import KnodeBrand
import SwiftUI
import UIKit

/// How Knode looks on iPhone and iPad, all of it, in the colours of knode.md (`src/index.css` of
/// knodemd/web): a rebrand changes this folder, and the paths of the
/// icon and the font files in `project.yml`.
///
/// - Colours and typefaces: here.
/// - `Theme.xcassets`: the two colours iOS reads before any code runs, the launch screen and the
///   accent. `ThemeTests` checks that they are the ones here.
/// - The icon comes from `brand/`, by one line of `project.yml` (Xcode takes no links to one).
/// - The files of the fonts are named there twice: to copy them and in `UIAppFonts`.
enum Theme {
    /// A colour in light and in dark.
    struct Ink: Equatable {
        var light: UInt32
        var dark: UInt32
        init(_ light: UInt32, _ dark: UInt32) { self.light = light; self.dark = dark }
        init(_ both: UInt32) { self.init(both, both) }
    }

    static let background = Ink(0xDBDFFF, 0x17123A)
    static let panel = Ink(0xEAECFF, 0x231D57)
    static let line = Ink(0xB3BBF5, 0x393278)
    static let text = Ink(0x17123A, 0xECEEFF)
    static let muted = Ink(0x453F7D, 0xB7B4E4)
    /// Controls: a deeper indigo in light, so it can be read.
    static let accent = Ink(0x4338CA, 0x818CF8)
    static let onAccent = Ink(0xFFFFFF, 0x0B0B14)
    /// The colour of the brand, for marks and fills.
    static let brand = Ink(0x4F46E5, 0x818CF8)
    static let onBrand = Ink(0xFFFFFF, 0x0B0B14)
    static let danger = Ink(0xA81B12, 0xFF9B9B)
    /// The bar over every screen while something records.
    static let recording = Ink(0xB42318)
    static let onRecording = Ink(0xFFFFFF)

    /// The typefaces, by their PostScript names.
    enum Typeface {
        /// All text, one name for each weight.
        static func text(_ weight: KFont.Weight) -> String { "Geist-\(weight.rawValue)" }
        static let code = "GeistMono-Regular"
        /// Large titles.
        static let display = KnodeFonts.blockName
        /// The headers of sections, in capitals.
        static let label = KnodeFonts.lineName
        /// Loads the fonts that come with the brand package.
        static func register() { _ = KnodeFonts.register() }
    }
}

extension Color {
    static let kBackground = Color(Theme.background)
    static let kPanel = Color(Theme.panel)
    static let kLine = Color(Theme.line)
    static let kText = Color(Theme.text)
    static let kMuted = Color(Theme.muted)
    static let kAccent = Color(Theme.accent)
    static let kOnAccent = Color(Theme.onAccent)
    static let kBrand = Color(Theme.brand)
    static let kOnBrand = Color(Theme.onBrand)
    static let kHighlight = Color.kBrand.opacity(0.16)
    static let kDanger = Color(Theme.danger)
    static let kRecording = Color(Theme.recording)
    static let kOnRecording = Color(Theme.onRecording)

    init(_ ink: Theme.Ink) { self.init(uiColor: UIColor(ink)) }
}

extension UIColor {
    /// Follows light and dark by itself.
    convenience init(_ ink: Theme.Ink) { self.init { UIColor(hex: $0.userInterfaceStyle == .dark ? ink.dark : ink.light) } }

    convenience init(hex: UInt32) {
        self.init(red: CGFloat((hex >> 16) & 0xFF) / 255, green: CGFloat((hex >> 8) & 0xFF) / 255, blue: CGFloat(hex & 0xFF) / 255, alpha: 1)
    }
}
