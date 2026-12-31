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
