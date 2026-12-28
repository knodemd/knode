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
                KFlow([
                    .init(.record, String(localized: "You record")),
                    .init(.private, String(localized: "Written on this Mac")),
                    .init(.note, String(localized: "Transcript and minutes"), isFilled: true),
                ])
                KHairline()
                KSettingRow(processor.isPaused ? String(localized: "Paused") : processor.current == nil ? String(localized: "Nothing to transcribe now") : String(localized: "Working"), detail: workDetail, symbol: .glyph(processor.isPaused ? .pause : .play)) {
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
                KExplanation(String(localized: "Names and terms Knode should know, one a line."))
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
                KExplanation(String(localized: "Up to \(Vocabulary.limit). They stay on this Mac."))
            }

            KSettingsSection(String(localized: "Better transcripts")) {
                KSettingRow(String(localized: "Transcription models"), detail: modelDetail, symbol: .glyph(models.state == .ready ? .done : .down)) { modelActions }
                KPoints([.init(.done, String(localized: "Far fewer mistakes")), .init(.people, String(localized: "Tells voices apart")), .init(.web, String(localized: "About 100 languages"))])
                if case .downloading(let value) = models.state { KProgress(value: value) }
                if case .failed(let message) = models.state { KErrorText(message) }
                if let error { KErrorText(error) }
            }
        }
        .onAppear { words = Vocabulary.stored(in: defaults).joined(separator: "\n") }
        .onChange(of: words) { Vocabulary.store(Vocabulary.parse(words), in: defaults) }
    }

    private var workDetail: String {
        if processor.isPaused { return String(localized: "Your recordings wait until you resume.") }
        if let job = processor.current { return RecordingStatusText.job(job) }
        return String(localized: "Recordings are transcribed on this Mac.")
    }

    private var size: String { models.model.size.formatted(.byteCount(style: .file)) }

    private var modelDetail: String {
        switch models.state {
        case .ready: String(localized: "Ready, \(size). For an old recording: Record > Transcribe Again.")
        case .downloading(let value): String(localized: "Downloading \(size) from huggingface.co, \(Int(value * 100))%")
        default: String(localized: "\(size), once, from huggingface.co. Until then, Apple’s speech recognition writes them.")
        }
    }

    @ViewBuilder private var modelActions: some View {
        switch models.state {
        case .ready:
            KButton(String(localized: "Remove"), icon: .delete, kind: .ghost, size: .small) {
                do { try models.remove(); error = nil } catch { self.error = error.localizedDescription }
            }
        case .downloading:
            KButton(String(localized: "Cancel"), size: .small) { models.cancel() }
        case .missing, .failed:
            KButton(String(localized: "Download \(size)"), icon: .down, size: .small) { models.download() }
        }
    }
}
