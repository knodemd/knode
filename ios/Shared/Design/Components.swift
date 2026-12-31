import KnodeBrand
import SwiftUI
import UIKit

/// The typefaces of Knode, every size growing with Dynamic Type.
/// Which they are is in `Theme`.
enum KFont {
    enum Weight: String { case regular = "Regular", medium = "Medium", semibold = "SemiBold", bold = "Bold" }

    static func text(_ style: Font.TextStyle, _ weight: Weight = .regular) -> Font {
        .custom(Theme.Typeface.text(weight), size: size(style), relativeTo: style)
    }

    static func mono(_ style: Font.TextStyle) -> Font {
        .custom(Theme.Typeface.code, size: size(style) - 1, relativeTo: style)
    }

    static func label(_ size: CGFloat = 13) -> Font {
        Theme.Typeface.register()
        return .custom(Theme.Typeface.label, size: size, relativeTo: .caption)
    }

    static func display(_ size: CGFloat) -> Font {
        Theme.Typeface.register()
        return .custom(Theme.Typeface.display, size: size, relativeTo: .largeTitle)
    }

    /// A number to compare with the one on another screen.
    static var number: Font {
        Theme.Typeface.register()
        return .custom(Theme.Typeface.code, size: 52, relativeTo: .largeTitle)
    }

    static func ui(_ name: String, _ size: CGFloat, _ style: UIFont.TextStyle) -> UIFont {
        Theme.Typeface.register()
        let base = UIFont(name: name, size: size) ?? .systemFont(ofSize: size)
        return UIFontMetrics(forTextStyle: style).scaledFont(for: base)
    }

    /// Body text leaning, for emphasis: the typeface has no italic, and SwiftUI shows it upright.
    static func slanted(_ weight: Weight = .regular) -> Font {
        let base = ui(Theme.Typeface.text(weight), 17, .body)
        var lean = CGAffineTransform(a: 1, b: 0, c: 0.2, d: 1, tx: 0, ty: 0)
        return Font(CTFontCreateCopyWithAttributes(base as CTFont, base.pointSize, &lean, nil))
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
    /// The lettering of the headers of sections: uppercase and slightly tracked out.
    func kLabel(_ size: CGFloat = 13) -> some View {
        font(KFont.label(size)).textCase(.uppercase).tracking(size * 0.02).lineLimit(1).minimumScaleFactor(0.6)
    }

    /// When, by whom, how large: small, in the typeface of the text.
    func kMeta(_ style: Font.TextStyle = .footnote) -> some View {
        font(KFont.text(style)).foregroundStyle(Color.kMuted)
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

/// A Knode icon beside text, growing with it as the person sets the size of the text.
struct Glyph: View {
    var glyph: KGlyph
    @ScaledMetric private var points: CGFloat

    init(_ glyph: KGlyph, points: CGFloat = 21, beside style: Font.TextStyle = .body) {
        self.glyph = glyph
        _points = ScaledMetric(wrappedValue: points, relativeTo: style)
    }

    var body: some View { Image(glyph: glyph, points: points.rounded()) }
}

/// A form in Knode's colours.
struct KForm<Content: View>: View {
    @ViewBuilder var content: Content

    var body: some View {
        ScrollViewReader { reader in
            Form { content.listRowBackground(Color.kPanel) }
                .scrollContentBackground(.hidden)
                // Behind the keyboard too: its corners are round.
                .background { Color.kBackground.ignoresSafeArea() }
                .environment(\.showInForm) { id in withAnimation { reader.scrollTo(id, anchor: .center) } }
        }
    }
}

extension KForm<EmptyView> {
    /// The row that says what went wrong.
    static var problem: String { "problem" }
}

extension EnvironmentValues {
    /// Brings the row with this id of the form into view.
    @Entry var showInForm: (@MainActor (String) -> Void)?
}

/// A label with a Knode icon.
struct KLabel: View {
    var title: LocalizedStringKey
    var glyph: KGlyph
    @ScaledMetric private var points: CGFloat

    init(_ title: LocalizedStringKey, glyph: KGlyph, points: CGFloat = 21) {
        self.title = title
        self.glyph = glyph
        _points = ScaledMetric(wrappedValue: points)
    }

    var body: some View {
        Label { Text(title) } icon: { Image(glyph: glyph, points: points.rounded()) }
    }
}

/// The icon of a space: its emoji, or the Knode mark.
struct SpaceIconView: View {
    var icon: String?
    @ScaledMetric private var points: CGFloat

    init(icon: String?, points: CGFloat = 21) {
        self.icon = icon
        _points = ScaledMetric(wrappedValue: points)
    }

    var body: some View {
        Group {
            if let icon { Text(icon).font(.system(size: points * 0.9)) } else { Image(glyph: .knode, points: points.rounded()) }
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
    static let key = KGlyph(rows: [" ###   ", "## ##  ", "## ##  ", " ###   ", "  #    ", "  ###  ", "  ##   "], title: "Key")
    static let bold = KGlyph(rows: ["#####  ", "##  ## ", "##  ## ", "#####  ", "##   ##", "##   ##", "###### "], title: "Bold")
    static let heading = KGlyph(rows: ["##   ##", "##   ##", "##   ##", "#######", "##   ##", "##   ##", "##   ##"], title: "Heading")
}
