import KnodeBrand
import SwiftUI
import UIKit

/// The colours of Knode, the same as the Mac app and knode.md, following light and dark by
/// themselves: ink, paper and indigo, and nothing else but one muted red.
extension Color {
    static let kBackground = Color(light: 0xF3F2EE, dark: 0x0B0B14)
    static let kPanel = Color(light: 0xFFFFFF, dark: 0x16162A)
    static let kLine = Color(light: 0xDAD8E2, dark: 0x24243B)
    static let kText = Color(light: 0x0B0B14, dark: 0xF3F2EE)
    static let kMuted = Color(light: 0x5E5D73, dark: 0xA3A2BA)
    /// Controls: ink on paper, indigo on ink. Indigo is never small text on paper.
    static let kAccent = Color(light: 0x0B0B14, dark: 0x818CF8)
    static let kOnAccent = Color(light: 0xF3F2EE, dark: 0x0B0B14)
    static let kIndigo = Color(light: 0x818CF8, dark: 0x818CF8)
    static let kHighlight = Color.kIndigo.opacity(0.16)
    static let kDanger = Color(light: 0xB42318, dark: 0xF87171)

    init(light: UInt32, dark: UInt32) {
        self.init(uiColor: UIColor { UIColor(hex: $0.userInterfaceStyle == .dark ? dark : light) })
    }
}

extension UIColor {
    convenience init(hex: UInt32) {
        self.init(red: CGFloat((hex >> 16) & 0xFF) / 255, green: CGFloat((hex >> 8) & 0xFF) / 255, blue: CGFloat(hex & 0xFF) / 255, alpha: 1)
    }
}

/// The typefaces of Knode, every size growing with Dynamic Type.
/// - Geist: all text. - Geist Mono: code. - Knode Line: small labels. - Knode Block: display.
enum KFont {
    enum Weight: String { case regular = "Regular", medium = "Medium", semibold = "SemiBold", bold = "Bold" }

    static func text(_ style: Font.TextStyle, _ weight: Weight = .regular) -> Font {
        .custom("Geist-\(weight.rawValue)", size: size(style), relativeTo: style)
    }

    static func mono(_ style: Font.TextStyle) -> Font {
        .custom("GeistMono-Regular", size: size(style) - 1, relativeTo: style)
    }

    static func label(_ size: CGFloat = 13) -> Font {
        _ = KnodeFonts.register()
        return .custom(KnodeFonts.lineName, size: size, relativeTo: .caption)
    }

    static func display(_ size: CGFloat) -> Font {
        _ = KnodeFonts.register()
        return .custom(KnodeFonts.blockName, size: size, relativeTo: .largeTitle)
    }

    static func ui(_ name: String, _ size: CGFloat, _ style: UIFont.TextStyle) -> UIFont {
        _ = KnodeFonts.register()
        let base = UIFont(name: name, size: size) ?? .systemFont(ofSize: size)
        return UIFontMetrics(forTextStyle: style).scaledFont(for: base)
    }

    private static func size(_ style: Font.TextStyle) -> CGFloat {
        switch style {
        case .largeTitle: 32
        case .title: 27
        case .title2: 22
        case .title3: 19
        case .headline, .body: 17
        case .callout: 16
        case .subheadline: 15
        case .footnote: 13
        case .caption: 12
        case .caption2: 11
        default: 17
        }
    }
}

extension View {
    /// Knode's pixel lettering for a small label: uppercase and slightly tracked out.
    func kLabel(_ size: CGFloat = 13) -> some View {
        font(KFont.label(size)).textCase(.uppercase).tracking(size * 0.02)
    }

    /// The base of every screen and sheet: Geist, Knode's text colour and tint.
    func knodeStyle() -> some View {
        font(KFont.text(.body)).foregroundStyle(Color.kText).tint(Color.kAccent)
    }
}

extension Image {
    /// A Knode icon as a template image, for the places that only draw images: toolbars, menus,
    /// swipe actions. It is decorative: the control it is in carries the name.
    init(glyph: KGlyph, points: CGFloat = 21) {
        self.init(uiImage: KGlyphImages.image(glyph, points: points))
    }
}

private enum KGlyphImages {
    private struct Key: Hashable { let glyph: KGlyph; let points: CGFloat }
    @MainActor private static var cache: [Key: UIImage] = [:]

    static func image(_ glyph: KGlyph, points: CGFloat) -> UIImage {
        MainActor.assumeIsolated {
            let key = Key(glyph: glyph, points: points)
            if let image = cache[key] { return image }
            let rect = CGRect(x: 0, y: 0, width: points, height: points)
            let image = UIGraphicsImageRenderer(size: rect.size).image { context in
                context.cgContext.addPath(KnodeGridShape(rows: glyph.rows).path(in: rect).cgPath)
                context.cgContext.fillPath(using: .evenOdd)
            }.withRenderingMode(.alwaysTemplate)
            cache[key] = image
            return image
        }
    }
}

/// A form in Knode's colours.
struct KForm<Content: View>: View {
    @ViewBuilder var content: Content

    var body: some View {
        Form { content.listRowBackground(Color.kPanel) }
            .scrollContentBackground(.hidden)
            .background(Color.kBackground)
    }
}

/// A label with a Knode icon.
struct KLabel: View {
    var title: LocalizedStringKey
    var glyph: KGlyph
    var points: CGFloat = 21

    init(_ title: LocalizedStringKey, glyph: KGlyph, points: CGFloat = 21) {
        self.title = title
        self.glyph = glyph
        self.points = points
    }

    var body: some View {
        Label { Text(title) } icon: { Image(glyph: glyph, points: points) }
    }
}

/// The icon of a space: its emoji, or the Knode mark.
struct SpaceIconView: View {
    var icon: String?
    var points: CGFloat = 21

    var body: some View {
        Group {
            if let icon { Text(icon).font(.system(size: points * 0.9)) } else { Image(glyph: .knode, points: points) }
        }
        .frame(width: points * 1.2, height: points * 1.2)
        .accessibilityHidden(true)
    }
}

/// The full-width button of a sheet.
struct KPrimaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(KFont.text(.body, .semibold))
            .foregroundStyle(Color.kOnAccent)
            .frame(maxWidth: .infinity, minHeight: 52)
            .background(Color.kAccent.opacity(isEnabled ? 1 : 0.4), in: .capsule)
            .scaleEffect(configuration.isPressed ? 0.98 : 1)
            .animation(.easeOut(duration: 0.1), value: configuration.isPressed)
    }
}

extension KGlyph {
    /// The icon of a kind of node.
    static func kind(_ kind: String) -> KGlyph {
        switch kind {
        case NodeKind.project: .folder
        case NodeKind.photo: .image
        case NodeKind.conversation: .chat
        case NodeKind.meeting: .people
        case NodeKind.voiceMemo, NodeKind.recording: .microphone
        case NodeKind.transcript: .text
        case "event", "calendar-event": .calendar
        case "mail", "email": .mail
        case "canvas": .canvas
        default: .note
        }
    }

    // Drawn for the app on the same 7 x 7 grid, as the Mac app draws its own.
    static let microphone = KGlyph(rows: ["  ###  ", "  ###  ", "# ### #", "# ### #", "#     #", " ##### ", "   #   "], title: "Microphone")
    static let play = KGlyph(rows: [" #     ", " ###   ", " ##### ", " ######", " ##### ", " ###   ", " #     "], title: "Play")
    static let pause = KGlyph(rows: [" ## ## ", " ## ## ", " ## ## ", " ## ## ", " ## ## ", " ## ## ", " ## ## "], title: "Pause")
    static let bold = KGlyph(rows: ["#####  ", "##  ## ", "##  ## ", "#####  ", "##   ##", "##   ##", "###### "], title: "Bold")
    static let heading = KGlyph(rows: ["##   ##", "##   ##", "##   ##", "#######", "##   ##", "##   ##", "##   ##"], title: "Heading")
}
