import Foundation

/// A sentence the core writes for people (`knode_format::Notice`): in English, with a stable key
/// and what fills it, so the app can say it in the person's language.
struct CoreNotice: Codable, Hashable, Sendable {
    var key: String
    var args: [String]?
    var message: String

    /// The sentence in the app's language, or the core's own when the app does not know the key.
    var text: String { CoreText.text(key, args ?? [], fallback: message) }
}

/// What the core says, in the app's language, and the names of its kinds and of the brand's icons.
///
/// The core answers in English with a key beside it. `Core.xcstrings` holds the translations by
/// key. It has English only for sync and people, whose core words are for developers; for the rest,
/// and for a key it does not have, the core's own words show.
enum CoreText {
    static func text(_ key: String, _ args: [String] = [], fallback: String, bundle: Bundle = .main) -> String {
        let found = bundle.localizedString(forKey: key, value: "", table: "Core")
        guard !found.isEmpty, found != key else { return fallback }
        return filled(found, with: args) ?? fallback
    }

    /// Puts `args` where `text` says `%1$@`, `%2$@`..., or `nil` when it asks for one there is not.
    static func filled(_ text: String, with args: [String]) -> String? {
        var out = ""
        var rest = Substring(text)
        while let place = rest.firstMatch(of: /%(\d+)\$@/) {
            guard let number = Int(place.1), args.indices.contains(number - 1) else { return nil }
            out += rest[..<place.range.lowerBound] + args[number - 1]
            rest = rest[place.range.upperBound...]
        }
        return out + rest
    }

    /// How a link reads, such as "part of". A kind the person made keeps its own words.
    static func link(_ label: String) -> String {
        text("link.\(label.replacing(" ", with: "_"))", fallback: label)
    }

    /// An error of the core by its stable kind, or its own words as a sentence.
    static func error(kind: String?, message: String) -> String {
        let sentence = message.prefix(1).uppercased() + message.dropFirst() + "."
        guard let kind else { return sentence }
        return text("error.\(kind)", fallback: sentence)
    }
}
