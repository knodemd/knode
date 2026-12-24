import SwiftUI

/// Settings > Recordings: the work under way, the person's own words, and the optional model for
/// the languages Apple's speech recognition does not know.
struct TranscriptionSettingsView: View {
    let processor: RecordingsProcessor
    let models: SpeechModelStore
    var defaults: UserDefaults = .standard
    @State private var words = ""
    @FocusState private var editing: Bool
    @State private var error: String?
    @Environment(\.kTheme) private var theme

    var body: some View {
        KSettingsPane {
            KSettingsSection(String(localized: "Transcription")) {
                KSettingRow(processor.isPaused ? String(localized: "Paused") : processor.current == nil ? String(localized: "Nothing to transcribe now") : String(localized: "Working"), detail: workDetail) {
                    KButton(processor.isPaused ? String(localized: "Resume") : String(localized: "Pause"), icon: processor.isPaused ? .play : .pause, size: .small) {
                        processor.isPaused ? processor.resume() : processor.pause()
                    }
                }
                if let job = processor.current { KProgress(value: job.progress) }
                ForEach(processor.failures) { failure in
                    KHairline()
                    RecordingFailureRow(failure: failure, processor: processor)
                }
            }

            KSettingsSection(String(localized: "Your words")) {
                KExplanation(String(localized: "Names, companies and jargon that come up in your recordings, one a line. Speech recognition listens for them from the next recording on."))
                TextEditor(text: $words)
                    .font(KFont.ui(13))
                    .foregroundStyle(theme.fg)
                    .scrollContentBackground(.hidden)
                    .scrollIndicators(.never)
                    .focused($editing)
                    .frame(height: 96)
                    .padding(6)
                    .background(RoundedRectangle(cornerRadius: KRadius.row, style: .continuous).fill(theme.field))
                    .overlay(RoundedRectangle(cornerRadius: KRadius.row, style: .continuous)
                        .strokeBorder(editing ? theme.indigo : theme.line, lineWidth: editing ? 1.5 : 1))
                    .accessibilityLabel("Your words")
                KExplanation(String(localized: "They stay on this Mac. The first \(Vocabulary.limit) are used."))
            }

            KSettingsSection(String(localized: "More languages")) {
                KSettingRow(String(localized: "\(models.model.name) model"), detail: modelDetail) { modelActions }
                if case .downloading(let value) = models.state { KProgress(value: value) }
                if models.state == .checking { KProgress() }
                if case .failed(let message) = models.state { KErrorText(message) }
                if let error { KErrorText(error) }
            }
        }
        .onAppear { words = Vocabulary.stored(in: defaults).joined(separator: "\n") }
        .onChange(of: words) { Vocabulary.store(Vocabulary.parse(words), in: defaults) }
    }

    private var workDetail: String {
        if processor.isPaused { return String(localized: "Recordings wait. What was under way starts again when you resume.") }
        if let job = processor.current { return RecordingStatusText.job(job) }
        return String(localized: "Recordings are transcribed on this Mac, one at a time. Nothing is sent anywhere.")
    }

    private var size: String { models.model.size.formatted(.byteCount(style: .file)) }

    private var modelDetail: String {
        switch models.state {
        case .ready: String(localized: "On this Mac, \(size). Used for languages Apple's speech recognition does not know.")
        case .downloading(let value): String(localized: "Downloading \(size) from huggingface.co, \(Int(value * 100))%")
        case .checking: String(localized: "Checking the download")
        default: String(localized: "Apple's speech recognition covers most languages. For the others, such as Basque, Galician or Bulgarian, download this model: \(size), once, from huggingface.co. Your audio never leaves this Mac.")
        }
    }

    @ViewBuilder private var modelActions: some View {
        switch models.state {
        case .ready:
            KButton(String(localized: "Remove"), icon: .delete, kind: .ghost, size: .small) {
                do { try models.remove(); error = nil } catch { self.error = error.localizedDescription }
            }
        case .downloading, .checking:
            KButton(String(localized: "Cancel"), size: .small) { models.cancel() }
        case .missing, .failed:
            KButton(String(localized: "Download \(size)"), icon: .down, size: .small) { models.download() }
        }
    }
}
