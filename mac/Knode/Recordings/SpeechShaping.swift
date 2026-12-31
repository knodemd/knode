import Foundation
import OSLog
import Speakers

/// A stretch of audio, in seconds.
struct SpeechSpan: Hashable, Sendable {
    var start: Double
    var end: Double
    var length: Double { end - start }
}

/// Cutting a recording into the pieces speech recognition reads well.
///
/// Whisper reads thirty seconds at a time. Given a whole meeting it writes words nobody said over the
/// silences ("Thank you.") and jumps over whole sentences. So it only gets the moments when someone
/// talks, each piece on its own, and a mistake in one never reaches the next.
enum SpeechPieces {
    /// The longest piece.
    static let longest = 27.0
    /// A pause longer than this ends a piece.
    static let pause = 1.2
    /// What is left around the speech, so that no first or last sound is cut.
    static let margin = 0.2

    static func make(_ speech: [SpeechSpan], duration: Double) -> [SpeechSpan] {
        var pieces: [SpeechSpan] = []
        for span in speech.sorted(by: { $0.start < $1.start }) where span.length > 0 {
            if let last = pieces.last, span.start - last.end <= pause, span.end - last.start <= longest {
                pieces[pieces.count - 1].end = max(last.end, span.end)
            } else {
                pieces.append(span)
            }
        }
        // The margin never reaches into the speech of the piece next to it.
        return pieces.enumerated().map { index, piece in
            let before = index > 0 ? (pieces[index - 1].end + piece.start) / 2 : 0
            let after = index + 1 < pieces.count ? (piece.end + pieces[index + 1].start) / 2 : duration
            return SpeechSpan(
                start: min(piece.start, max(piece.start - margin, before)),
                end: max(piece.end, min(piece.end + margin, after))
            )
        }
    }
}

/// What the microphone heard of the speakers. Without headphones, the other people of a call come out of
/// the Mac and into its microphone, and their words would be written twice, the second time as the
/// person's own.
enum Echo {
    /// How far apart, in milliseconds, the two tracks may hear the same words. A word of a long
    /// sentence is placed by its order in it, so this leaves room for someone who slows down.
    private static let reach = 2500

    /// The person's segments without those that repeat what the others said at that moment.
    static func removed(from own: [TranscriptSegment], heardIn others: [TranscriptSegment]) -> [TranscriptSegment] {
        guard !others.isEmpty else { return own }
        let heard = others.flatMap { segment in
            let said = words(segment.text)
            let each = Double(segment.endMs - segment.startMs) / Double(max(said.count, 1))
            return said.enumerated().map { (word: $1, at: segment.startMs + Int((Double($0) + 0.5) * each)) }
        }.sorted { $0.at < $1.at }
        return own.filter { segment in
            let said = words(segment.text)
            // A "yes" or an "exactly" may well be said by both.
            guard said.count >= 3 else { return true }
            let near = heard.filter { $0.at >= segment.startMs - reach && $0.at <= segment.endMs + reach }.map(\.word)
            // An echo is the same words together. The same common words, scattered over a long
            // sentence of someone else, are chance; and a few words have to be all there.
            let needed = said.count < 6 ? said.count : Int((Double(said.count) * 0.7).rounded(.up))
            let run = said.count + max(1, said.count / 3)
            return !(0..<max(near.count - needed + 1, 0)).contains { start in
                shared(said, Array(near[start..<min(start + run, near.count)])) >= needed
            }
        }
    }

    private static func words(_ text: String) -> [String] {
        text.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: nil)
            .split { !$0.isLetter && !$0.isNumber }.map(String.init)
    }

    /// How many words of one are in the other in the same order.
    private static func shared(_ a: [String], _ b: [String]) -> Int {
        guard !a.isEmpty, !b.isEmpty else { return 0 }
        var row = Array(repeating: 0, count: b.count + 1)
        for word in a {
            var diagonal = 0
            for index in b.indices {
                let above = row[index + 1]
                row[index + 1] = word == b[index] ? diagonal + 1 : max(above, row[index])
                diagonal = above
            }
        }
        return row[b.count]
    }
}

/// Giving each word of a track to the voice that said it.
enum Voices {
    /// Who talks when in a file, or nothing without the models. A transcript without names is better
    /// than none, so a failure here is no failure; it is logged, or nobody would know why.
    static func turns(of file: URL, models: URL?) async throws -> [VoiceTurn] {
        guard let models else { return [] }
        do {
            return try await VoiceSeparation.turns(of: file, models: models, revision: SpeechModel.voicesRevision)
        } catch {
            try Task.checkCancellation()
            Logger(subsystem: "md.knode", category: "recordings").error("The voices could not be told apart: \(error)")
            return []
        }
    }

    /// The two sides of a recording in time order, without what the microphone heard of the speakers.
    static func together(own: [TranscriptSegment], others: [TranscriptSegment]) -> [TranscriptSegment] {
        (Echo.removed(from: own, heardIn: others).map { ($0, 0) } + others.map { ($0, 1) })
            .sorted { ($0.0.startMs, $0.1) < ($1.0.startMs, $1.1) }.map(\.0)
    }

    /// Shorter than this, a voice is a cough, a laugh or a mistake, not one more person.
    private static let least = 4000

    /// The segments with the name of who talks, cut where the voice changes. With one voice there is
    /// no one to tell apart, and they keep the name they have.
    static func named(_ sentences: [[HeardWord]], turns: [VoiceTurn], as alone: String?) -> [TranscriptSegment] {
        var spoken: [String: Int] = [:]
        for turn in turns { spoken[turn.voice, default: 0] += turn.endMs - turn.startMs }
        let real = Set(spoken.filter { $0.value >= least }.keys)
        let turns = turns.filter { real.contains($0.voice) }

        var found: [(voice: String?, segment: TranscriptSegment)] = []
        for sentence in sentences {
            for run in runs(of: sentence, in: turns) {
                let text = run.words.map(\.text).joined().trimmingCharacters(in: .whitespacesAndNewlines)
                guard !text.isEmpty, let first = run.words.first, let last = run.words.last else { continue }
                found.append((run.voice, TranscriptSegment(startMs: first.startMs, endMs: max(last.endMs, first.startMs), speaker: alone, text: text)))
            }
        }
        // Numbered in the order they first talk.
        var order: [String] = []
        for voice in found.compactMap(\.voice) where !order.contains(voice) { order.append(voice) }
        guard order.count > 1 else { return found.map(\.segment) }
        return found.map { voice, segment in
            var segment = segment
            segment.speaker = voice.flatMap(order.firstIndex).map { TranscriptSegment.speaker($0 + 1) } ?? alone
            return segment
        }
    }

    /// A sentence cut where the voice changes. The times of the words are not exact, so a change takes
    /// a few words: fewer go with the voices around them.
    private static func runs(of sentence: [HeardWord], in turns: [VoiceTurn]) -> [(voice: String?, words: [HeardWord])] {
        var runs: [(voice: String?, words: [HeardWord])] = []
        for word in sentence {
            let voice = voice(at: (word.startMs + word.endMs) / 2, in: turns)
            if let last = runs.last, last.voice == voice { runs[runs.count - 1].words.append(word) } else { runs.append((voice, [word])) }
        }
        while runs.count > 1, let short = runs.indices.min(by: { runs[$0].words.count < runs[$1].words.count }), runs[short].words.count < 4 {
            let neighbour: Int
            if short == 0 { neighbour = 1 } else if short == runs.count - 1 { neighbour = short - 1 } else {
                neighbour = runs[short - 1].words.count >= runs[short + 1].words.count ? short - 1 : short + 1
            }
            let voice = runs[neighbour].voice
            runs[min(short, neighbour)] = (voice, runs[min(short, neighbour)].words + runs[max(short, neighbour)].words)
            runs.remove(at: max(short, neighbour))
            // The neighbours of what was joined may be the same voice now.
            var index = 1
            while index < runs.count {
                if runs[index].voice == runs[index - 1].voice {
                    runs[index - 1].words += runs[index].words
                    runs.remove(at: index)
                } else { index += 1 }
            }
        }
        return runs
    }

    /// Who talks at a moment: the shortest turn over it (someone who cuts in), else the closest one.
    private static func voice(at ms: Int, in turns: [VoiceTurn]) -> String? {
        let over = turns.filter { $0.startMs <= ms && ms < $0.endMs }
        if let turn = over.min(by: { $0.endMs - $0.startMs < $1.endMs - $1.startMs }) { return turn.voice }
        return turns.min { distance($0, ms) < distance($1, ms) }?.voice
    }

    private static func distance(_ turn: VoiceTurn, _ ms: Int) -> Int {
        ms < turn.startMs ? turn.startMs - ms : max(ms - turn.endMs, 0)
    }
}
