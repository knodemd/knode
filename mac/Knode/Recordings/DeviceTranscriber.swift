import Foundation

/// Speech recognition on this device: Apple's, which needs no download, or Whisper for who chose its
/// large models. Both tell the voices apart once the small models that do it are here.
struct DeviceTranscriber: Transcriber {
    var apple = SpeechAnalyzerTranscriber()
    var words: @Sendable () -> [String] = { Vocabulary.stored() }
    var preferredLanguages: @Sendable () -> [String] = { Locale.preferredLanguages }
    /// The folder with the Whisper models, or `nil` while they are not on this device. It waits for a
    /// download under way: a meeting is written once, and well.
    var models: @Sendable () async -> URL?
    /// The folder with the models that tell voices apart, or `nil` without them.
    var voices: @Sendable () async -> URL? = { nil }
    /// Whether the graphics chip may be used now: iOS keeps it from an app that is not on screen.
    var mayUseGPU: @Sendable () async -> Bool = { true }

    func transcribe(_ tracks: [RecordedTrack], locale: Locale?, progress: @escaping @Sendable (Double) -> Void) async throws -> Transcript {
        let folder = await models()
        let voices = await voices()
        try Task.checkCancellation()
        if let folder, locale.map(WhisperTranscriber.knows) ?? true {
            let onGPU = await mayUseGPU()
            let engine = WhisperEngine(model: SpeechModel.writer(in: folder), detector: SpeechModel.detector(in: folder), useGPU: onGPU)
            do {
                return try await WhisperTranscriber(engine: engine, voices: voices, words: words(), preferredLanguages: preferredLanguages())
                    .transcribe(tracks, locale: locale, progress: progress)
            } catch {
                // The app left the screen and iOS took the graphics chip away: nothing is wrong with
                // the recording, and it goes on where it was.
                if onGPU, await !mayUseGPU() { throw CancellationError() }
                throw error
            }
        }
        if let locale, folder == nil, WhisperTranscriber.knows(locale) {
            let known = await SpeechAnalyzerTranscriber.supportedLocales()
            guard TranscriptionLocale.bestMatch(preferred: [locale.identifier(.bcp47)], supported: known) != nil else {
                throw TranscriptionError.needsModel(Self.name(of: locale))
            }
        }
        var apple = apple
        apple.voices = voices
        apple.words = words
        apple.preferredLanguages = preferredLanguages
        return try await apple.transcribe(tracks, locale: locale, progress: progress)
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
