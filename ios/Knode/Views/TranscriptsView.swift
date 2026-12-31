import SwiftUI

extension SpeechModelStore {
    /// In one or two words, for the list of settings.
    var title: LocalizedStringResource {
        switch state {
        case .missing: "Off"
        case .downloading: "Downloading"
        case .ready: "On"
        case .failed: "Needs you"
        }
    }
}

/// Better transcripts: the models that write down recordings, and their download.
struct TranscriptsView: View {
    @Environment(AppModel.self) private var model
    @State private var deleting = false

    private var speech: SpeechModelStore { model.recorder.speech }

    var body: some View {
        KForm {
            Section {
                SyncHeading(glyph: .microphone, title: Text("Write down every word"),
                            message: Text("Recordings are written with far fewer mistakes, in about 100 languages, and each voice in a meeting is told apart. It works on this device: what is said never leaves it."))
            }
            switch speech.state {
            case .missing:
                Section {
                    Button("Turn On and Download") { model.recorder.getSpeechModels() }.accessibilityIdentifier("transcripts-on")
                    SpeechMobileData()
                } footer: {
                    Text("It needs models of \(speech.size), downloaded once from huggingface.co. They are not in your backups. Until you turn it on, Apple's speech recognition writes your recordings.").kMeta()
                }
            case .downloading(let done):
                Section {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Downloading").font(KFont.text(.body, .semibold))
                        ProgressView(value: done)
                        Text("\(Int(done * 100))% of \(speech.size)").kMeta().monospacedDigit()
                    }
                    .padding(.vertical, 4)
                    .accessibilityElement(children: .combine)
                    SpeechMobileData()
                    Button("Stop") { model.recorder.stopSpeechModels() }
                } footer: { Text("You can leave Knode meanwhile. What you record is written down when it is ready.").kMeta() }
            case .failed(let message):
                Section {
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        Glyph(.warning, points: 14, beside: .subheadline).foregroundStyle(Color.kDanger).accessibilityHidden(true)
                        Text(message).font(KFont.text(.subheadline))
                    }
                    .accessibilityElement(children: .combine)
                    Button("Try Again") { model.recorder.getSpeechModels() }
                } footer: { Text("Until then, Apple's speech recognition writes your recordings.").kMeta() }
                Section { Button("Turn Off", role: .destructive) { model.recorder.stopSpeechModels() } }
            case .ready:
                Section { Button("Turn Off and Delete the Models…", role: .destructive) { deleting = true } } footer: {
                    Text("A long meeting takes a while to write down. Keep Knode open, or leave this device charging: it goes on where it was.").kMeta()
                }
            }
        }
        .navigationTitle("Better transcripts")
        .navigationBarTitleDisplayMode(.inline)
        .confirmationDialog("Delete the transcription models?", isPresented: $deleting, titleVisibility: .visible) {
            Button("Delete", role: .destructive) { Task { await model.recorder.deleteSpeechModels() } }
        } message: { Text("Your recordings and transcripts stay as they are. You can download the models again.") }
    }
}

extension SpeechModelStore {
    var size: String { model.size.formatted(.byteCount(style: .file)) }
}

/// Whether the models may come without Wi-Fi.
struct SpeechMobileData: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        Toggle("Use mobile data too", isOn: Binding { model.recorder.speech.mobileData } set: { model.recorder.setSpeechMobileData($0) })
    }
}
