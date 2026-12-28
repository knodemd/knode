import SwiftUI

/// The picture of an app things come from: its logo drawn the Knode way, white on the colour of the
/// brand, so every connection looks like part of the same set, as on knode.md. An app with no logo
/// here shows its first letter, and a kind of thing its Knode icon.
struct SourceIcon: View {
    let sourceID: String
    var size: CGFloat = 36
    @Environment(\.kTheme) private var theme

    /// Apps whose logo Knode has not drawn.
    static let letters = ["bear": "B", "readwise": "R", "readwise-api": "R", "discord": "D"]

    var body: some View {
        RoundedRectangle(cornerRadius: size * 0.28, style: .continuous)
            .fill(theme.accent)
            .overlay {
                let id = sourceID.lowercased()
                if let logo = KLogo(id) {
                    logo.fill(theme.onAccent, style: FillStyle(eoFill: true)).frame(width: size * 0.56, height: size * 0.56)
                } else if let letter = Self.letters[id] {
                    Text(letter).kBlockStyle(size * 0.52).foregroundStyle(theme.onAccent)
                } else {
                    KIcon(Self.glyph(for: id), points: (size * 0.5 / 3.5).rounded() * 3.5, color: theme.onAccent)
                }
            }
            .frame(width: size, height: size)
            .accessibilityHidden(true)
    }

    /// The Knode icon of a source with neither logo nor letter, by what its id says it is.
    static func glyph(for sourceID: String) -> KGlyph {
        func has(_ words: String...) -> Bool { words.contains { sourceID.contains($0) } }
        if has("mail", "imap") { return .mail }
        if has("calendar") { return .calendar }
        if has("photo") { return .image }
        if has("message", "chat") { return .chat }
        if has("note") { return .note }
        return .import
    }
}
