import Foundation

/// A word a recogniser heard, with the space or punctuation around it, and when.
struct HeardWord: Codable, Hashable, Sendable {
    var text: String
    var startMs: Int
    var endMs: Int

    /// The words cut into sentences: at a full stop, at a pause, or where one grows long, since
    /// some recognisers write no full stops.
    static func sentences(_ words: [HeardWord]) -> [TranscriptSegment] {
        grouped(words).compactMap { sentence in
            let text = sentence.map(\.text).joined().trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty, let start = sentence.map(\.startMs).min(), let end = sentence.map(\.endMs).max() else { return nil }
            return TranscriptSegment(startMs: start, endMs: end, speaker: nil, text: text)
        }
    }

    /// The words of each sentence.
    static func grouped(_ words: [HeardWord]) -> [[HeardWord]] {
        var sentences: [[HeardWord]] = []
        var current: [HeardWord] = []
        func flush() {
            if !current.isEmpty { sentences.append(current) }
            current = []
        }
        var length = 0
        for word in words {
            if let last = current.last, word.startMs - last.endMs > 1500 || length > 400 { flush() }
            if current.isEmpty { length = 0 }
            current.append(word)
            length += word.text.count
            if let last = word.text.trimmingCharacters(in: .whitespacesAndNewlines).last, ".?!…。？！".contains(last) { flush() }
        }
        flush()
        return sentences
    }
}

/// The person's own words, names and jargon, given to speech recognition.
enum Vocabulary {
    /// As many as Apple's recognition is meant to be given.
    static let limit = 100

    private static let key = "recordings.words"

    /// The words kept on this Mac.
    static func stored(in defaults: UserDefaults = .standard) -> [String] {
        defaults.stringArray(forKey: key) ?? []
    }

    static func store(_ words: [String], in defaults: UserDefaults = .standard) {
        defaults.set(words, forKey: key)
    }

    /// The words of a text the person typed, one a line or separated by commas, each once.
    static func parse(_ text: String) -> [String] {
        var seen: Set<String> = []
        return text.split(whereSeparator: { $0.isNewline || $0 == "," })
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty && seen.insert($0.lowercased()).inserted }
            .prefix(limit).map { $0 }
    }

    /// Where a recogniser that listens for the words heard one, in time order.
    static func heard(_ words: [String], in stream: [HeardWord]) -> [HeardWord] {
        let tokens = stream.map { letters($0.text) }
        var found: [HeardWord] = []
        for word in words {
            // A recogniser may hand over "Zethro Vask" as one run or as two: only the letters count.
            let wanted = letters(word)
            guard !wanted.isEmpty else { continue }
            for start in tokens.indices where !tokens[start].isEmpty {
                var said = "", end = start
                while end < tokens.count, said.count < wanted.count {
                    said += tokens[end]
                    end += 1
                }
                guard said == wanted else { continue }
                found.append(HeardWord(text: word, startMs: stream[start].startMs, endMs: stream[end - 1].endMs))
            }
        }
        return found.sorted { $0.startMs < $1.startMs }
    }

    /// The text with each word of `heard` in place of what was written at that moment, when the two
    /// are spelled alike enough to be the same sound. Anything else stays as it was.
    static func correct(_ text: [HeardWord], with heard: [HeardWord]) -> [HeardWord] {
        var text = text
        for word in heard {
            let covered = text.indices.filter { index in
                let run = text[index]
                let shared = min(run.endMs, word.endMs) - max(run.startMs, word.startMs)
                return !letters(run.text).isEmpty && shared * 2 > max(run.endMs - run.startMs, 1)
            }
            guard let first = covered.first, let last = covered.last else { continue }
            let written = text[first...last].map(\.text).joined()
            guard likeness(letters(written), letters(word.text)) >= 0.4 else { continue }
            let lead = written.prefix { $0.isWhitespace }
            let tail = String(written.reversed().prefix { $0.isPunctuation || $0.isWhitespace }.reversed())
            text.replaceSubrange(first...last, with: [HeardWord(
                text: lead + word.text + tail, startMs: text[first].startMs, endMs: text[last].endMs
            )])
        }
        return text
    }

    private static func letters(_ text: String) -> String {
        text.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: nil).filter { $0.isLetter || $0.isNumber }
    }

    /// From 0 (nothing alike) to 1 (the same letters), by edit distance.
    static func likeness(_ a: String, _ b: String) -> Double {
        let a = Array(a), b = Array(b)
        guard !a.isEmpty, !b.isEmpty else { return 0 }
        var row = Array(0...b.count)
        for i in 1...a.count {
            var diagonal = row[0]
            row[0] = i
            for j in 1...b.count {
                let previous = row[j]
                row[j] = min(row[j] + 1, row[j - 1] + 1, diagonal + (a[i - 1] == b[j - 1] ? 0 : 1))
                diagonal = previous
            }
        }
        return 1 - Double(row[b.count]) / Double(max(a.count, b.count))
    }
}
