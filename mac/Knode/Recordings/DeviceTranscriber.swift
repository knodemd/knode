import Foundation

/// Speech recognition on this Mac: Apple's, and Whisper for a language Apple's does not know, when
/// the person has downloaded its model.
struct DeviceTranscriber: Transcriber {
    var apple = SpeechAnalyzerTranscriber()
    var words: @Sendable () -> [String] = { Vocabulary.stored() }
    var preferredLanguages: @Sendable () -> [String] = { Locale.preferredLanguages }
    /// The Whisper model, or `nil` while it is not on this Mac.
    var whisperModel: @Sendable () -> URL? = {
        let model = SpeechModelFile.whisper
        let location = model.location()
        return SpeechModelStore.isInstalled(model, at: location) ? location : nil
    }

    func transcribe(_ tracks: [RecordedTrack], locale: Locale?, progress: @escaping @Sendable (Double) -> Void) async throws -> Transcript {
        let model = whisperModel()
        let whisper = model.map { WhisperTranscriber(engine: WhisperEngine(model: $0), words: words()) }
        var apple = apple
        apple.words = words
        apple.preferredLanguages = preferredLanguages

        let known = await SpeechAnalyzerTranscriber.supportedLocales()
        var locale = locale
        if locale == nil, let whisper, Self.speaksUnknownLanguage(preferredLanguages(), known: known) {
            // One of the person's languages is one Apple's recognition does not know, so it would
            // hear another in it: Whisper listens first to say which it is.
            let track = tracks.first { $0.role == .microphone } ?? tracks.first
            if let track, let heard = try await whisper.language(of: track.url) {
                locale = Self.locale(for: heard, preferred: preferredLanguages())
            }
        }
        guard let wanted = locale, TranscriptionLocale.bestMatch(preferred: [wanted.identifier(.bcp47)], supported: known) == nil else {
            return try await apple.transcribe(tracks, locale: locale, progress: progress)
        }
        guard WhisperTranscriber.knows(wanted) else { throw TranscriptionError.unsupportedLocale(wanted.identifier(.bcp47)) }
        guard let whisper else { throw TranscriptionError.needsModel(Self.name(of: wanted)) }
        var transcript = try await whisper.transcribe(tracks, locale: wanted, progress: progress)
        transcript.engine = .whisper
        return transcript
    }

    static func speaksUnknownLanguage(_ preferred: [String], known: [Locale]) -> Bool {
        preferred.contains { identifier in
            TranscriptionLocale.bestMatch(preferred: [identifier], supported: known) == nil
                && WhisperTranscriber.knows(Locale(identifier: identifier))
        }
    }

    /// The person's own locale for a language, such as `es-ES` for Spanish, else the language.
    static func locale(for language: Locale, preferred: [String]) -> Locale {
        preferred.map(Locale.init(identifier:)).first {
            $0.language.languageCode?.identifier == language.language.languageCode?.identifier
        } ?? language
    }

    /// A language as the person calls it.
    static func name(of locale: Locale) -> String {
        Locale.current.localizedString(forIdentifier: locale.identifier) ?? locale.identifier(.bcp47)
    }

    /// The languages a recording can be transcribed in: the person's own, then every other.
    static func languages(preferred: [String] = Locale.preferredLanguages) async -> (own: [Locale], others: [Locale]) {
        let known = await SpeechAnalyzerTranscriber.supportedLocales() + WhisperTranscriber.languages
        var seen: Set<String> = []
        func isNew(_ locale: Locale) -> Bool {
            locale.language.languageCode.map { seen.insert($0.identifier).inserted } ?? false
        }
        let own = preferred.map(Locale.init(identifier:)).filter { locale in
            known.contains { $0.language.languageCode == locale.language.languageCode } && isNew(locale)
        }
        let others = known.compactMap { $0.language.languageCode.map { Locale(identifier: $0.identifier) } }
            .filter(isNew)
            .sorted { name(of: $0).localizedCompare(name(of: $1)) == .orderedAscending }
        return (own, others)
    }
}
