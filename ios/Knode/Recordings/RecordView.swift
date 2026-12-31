import KnodeCore
import SwiftUI

/// Recording, from the consent explanation of the first time to the note it becomes.
struct RecordView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var consented = false

    var body: some View {
        NavigationStack {
            Group {
                if model.recorder.phase != .idle {
                    LiveRecording(recorder: model.recorder)
                } else if model.library.settings.recordingConsent || consented {
                    RecordingSetup()
                } else {
                    ConsentView {
                        model.library.settings.recordingConsent = true
                        consented = true
                    }
                }
            }
            .background(Color.kBackground)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    // While it records, closing the sheet leaves it recording, under the red bar.
                    Button(model.recorder.isRecording ? "Hide" : "Cancel") { dismiss() }
                }
            }
        }
        .presentationDetents([.large])
        .onChange(of: model.recorder.phase) { before, now in
            // Stopped from the Lock Screen, or by itself.
            if before == .saving, now == .idle { dismiss() }
        }
    }
}

private struct ConsentView: View {
    var accept: () -> Void

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                Text("Before you record").kLabel().foregroundStyle(Color.kMuted)
                Text("Ask everyone first").font(KFont.text(.title, .semibold))
                Text("Knode records on this device and turns what is said into text on this device. Nothing is sent anywhere.")
                Text("In some places the law requires every participant to agree before a conversation is recorded. You are responsible for asking them.")
                Text("Nothing is ever recorded unless you start it, and a red bar shows for as long as it records.")
            }
            .lineSpacing(5)
            .padding(24)
            .frame(maxWidth: 560)
            .frame(maxWidth: .infinity)
        }
        .safeAreaInset(edge: .bottom) {
            Button("I Understand", action: accept).buttonStyle(KPrimaryButtonStyle()).padding(24).frame(maxWidth: 560)
        }
    }
}

/// What to record and where it goes.
private struct RecordingSetup: View {
    @Environment(AppModel.self) private var model
    @State private var kind = RecordingModel.Kind.voiceNote
    @State private var title = ""
    @State private var space = ""
    @State private var project = ""
    @State private var projects: [Project] = []
    @State private var starting = false
    @State private var better = false
    @State private var voices = true

    var body: some View {
        KForm {
            Section {
                Picker("What to record", selection: $kind) {
                    Text("Voice note").tag(RecordingModel.Kind.voiceNote)
                    Text("Meeting").tag(RecordingModel.Kind.meeting)
                }
                .pickerStyle(.segmented)
                .listRowBackground(Color.clear)
                .listRowInsets(EdgeInsets())
            } footer: {
                if kind == .meeting { Text("For people in the same room. Ask everyone before you start.") }
            }
            if !model.recorder.stuck.isEmpty { StuckRecordings(recorder: model.recorder) }
            Section {
                TextField(defaultTitle, text: $title)
                Picker("Space", selection: $space) {
                    ForEach(model.spaces.filter { model.sync.canWrite(in: $0.id) }) { Text($0.name).tag($0.id) }
                }
                if !projects.isEmpty {
                    Picker("Project", selection: $project) {
                        Text("None").tag("")
                        ForEach(projects) { Text($0.node.title).tag($0.id) }
                    }
                }
            }
            if kind == .meeting, let small = model.recorder.speech.voices, small.state != .ready {
                Section { Toggle("Tell voices apart", isOn: $voices).disabled(small.isBusy) } footer: {
                    if case .failed(let message) = small.state { Text(message) } else {
                        Text("Who says what in the transcript. It downloads \(small.size), once, from huggingface.co.")
                    }
                }
            }
            switch model.recorder.speech.state {
            case .missing, .failed:
                Section {
                    Toggle("Better transcripts", isOn: $better)
                    if better { SpeechMobileData() }
                } footer: {
                    Text("Fewer mistakes, for who records often. It downloads \(model.recorder.speech.size), once, from huggingface.co. Without it, Apple's speech recognition writes them. What is said never leaves this device.")
                }
            case .downloading(let done):
                Section {} footer: { Text("The transcription models are downloading, \(Int(done * 100))%. What you record is written down when they are ready.") }
            case .ready: EmptyView()
            }
        }
        .navigationTitle("Record")
        .navigationBarTitleDisplayMode(.inline)
        .safeAreaInset(edge: .bottom) {
            Button(action: start) {
                Circle().fill(Color.kDanger).padding(6)
                    .overlay { Circle().stroke(Color.kText, lineWidth: 3) }
                    .frame(width: 76, height: 76)
            }
            .buttonStyle(.plain)
            .disabled(starting)
            .padding(.bottom, 24)
            .accessibilityLabel("Start recording")
            .accessibilityIdentifier("start-recording")
        }
        .onAppear { if space.isEmpty { space = model.recordingSpace?.id ?? "" } }
        .task(id: space) {
            project = ""
            guard let chosen = model.spaces.first(where: { $0.id == space }) else { return }
            let store = chosen.id == model.space.id ? model.store : model.library.store(for: chosen)
            projects = (try? await store.projects()) ?? []
            if chosen.id != model.space.id { await store.release() }
            if case .project(let id, _)? = model.section, projects.contains(where: { $0.id == id }) { project = id }
        }
    }

    private var defaultTitle: String { RecordingModel.title(for: kind) }

    private func start() {
        guard let chosen = model.spaces.first(where: { $0.id == space }) else { return }
        starting = true
        let name = title.trimmingCharacters(in: .whitespaces)
        Task {
            defer { starting = false }
            do {
                try await model.recorder.start(kind, title: name.isEmpty ? defaultTitle : name, in: chosen, project: project.isEmpty ? nil : project)
                if voices, kind == .meeting { model.recorder.getVoiceModels() }
                if better, model.recorder.speech.state != .ready { model.recorder.getSpeechModels() }
            } catch { model.show(error) }
        }
    }
}

/// The recordings that could not go into a space, with their sound to share or delete.
private struct StuckRecordings: View {
    var recorder: RecordingModel
    @State private var deleting: RecordingModel.Stuck?

    var body: some View {
        Section {
            ForEach(recorder.stuck) { recording in
                VStack(alignment: .leading, spacing: 8) {
                    Text(recording.title).font(KFont.text(.body, .medium))
                    Text(recording.reason).kMeta()
                    HStack(spacing: 20) {
                        ShareLink(item: recording.file) { Text("Share") }
                        Button("Try Again") { Task { await recorder.recoverInterrupted() } }
                        Button("Delete", role: .destructive) { deleting = recording }.foregroundStyle(Color.kDanger)
                    }
                    .font(KFont.text(.subheadline, .semibold))
                    .buttonStyle(.borderless)
                }
                .padding(.vertical, 4)
            }
        } header: { Text("Not saved into a space") }
        .confirmationDialog("Delete this recording?", isPresented: Binding { deleting != nil } set: { if !$0 { deleting = nil } }, titleVisibility: .visible, presenting: deleting) { recording in
            Button("Delete", role: .destructive) { recorder.delete(recording) }
        } message: { _ in Text("Its sound is not kept anywhere else.") }
    }
}

private struct LiveRecording: View {
    var recorder: RecordingModel
    @Environment(AppModel.self) private var model
    @State private var discarding = false

    var body: some View {
        // With large text or the phone on its side it scrolls, and the buttons stay in reach.
        ViewThatFits(in: .vertical) {
            VStack(spacing: 0) {
                Spacer(minLength: 24)
                state
                Spacer(minLength: 24)
            }
            ScrollView { state.padding(.vertical, 16) }
        }
        .padding(.horizontal, 24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .safeAreaInset(edge: .bottom) { buttons.padding(.horizontal, 24).padding(.vertical, 16) }
        .onChange(of: status) { AccessibilityNotification.Announcement(status).post() }
        .confirmationDialog("Discard this recording?", isPresented: $discarding, titleVisibility: .visible) {
            Button("Discard", role: .destructive) { recorder.discard(); model.sheet = nil }
        } message: { Text("What you recorded is not kept anywhere.") }
    }

    private var state: some View {
        VStack(spacing: 28) {
            HStack(spacing: 10) {
                switch recorder.phase {
                case .recording: Circle().fill(Color.kDanger).frame(width: 10, height: 10)
                case .saving: ProgressView()
                default: Glyph(.pause, points: 16, beside: .body).foregroundStyle(Color.kMuted).accessibilityHidden(true)
                }
                Text(status)
            }
            .font(KFont.text(.body, .medium))
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("recording-state")
            RecordedTime(recorder: recorder)
                .font(KFont.display(56))
                .minimumScaleFactor(0.5).lineLimit(1)
                .foregroundStyle(recorder.phase == .recording ? Color.kText : Color.kMuted)
            LevelMeter(recorder: recorder)
            Text(hint)
                .font(KFont.text(.subheadline)).foregroundStyle(Color.kMuted).multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: 420)
        }
    }

    private var hint: LocalizedStringKey {
        if recorder.phase == .saving { return "The sound is already safe on this device." }
        if recorder.wasInterrupted { return "A call or another app has the microphone. What you recorded is safe." }
        if recorder.phase == .paused { return "What you recorded is safe. Go on whenever you want." }
        return "You can lock the screen or use other apps: it goes on recording."
    }

    private var buttons: some View {
        HStack(spacing: 44) {
            round(.delete, "Discard") { discarding = true }
            Button(action: stop) {
                RoundedRectangle(cornerRadius: 6).fill(Color.kDanger).frame(width: 30, height: 30)
                    .frame(width: 76, height: 76).overlay { Circle().stroke(Color.kText, lineWidth: 3) }.contentShape(.circle)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Stop and save")
            .accessibilityIdentifier("stop-recording")
            if recorder.phase == .paused {
                round(.play, "Continue") {
                    if !recorder.resume() { UINotificationFeedbackGenerator().notificationOccurred(.error) }
                }
            } else {
                round(.pause, "Pause") { recorder.pause() }
            }
        }
        .disabled(recorder.phase == .saving)
        .opacity(recorder.phase == .saving ? 0.4 : 1)
        .frame(maxWidth: .infinity)
    }

    private var status: String {
        switch recorder.phase {
        case .paused: recorder.wasInterrupted ? String(localized: "Paused by a call or another app") : String(localized: "Paused")
        case .saving: String(localized: "Saving")
        default: String(localized: "Recording into \(recorder.spaceName)")
        }
    }

    private func round(_ glyph: KGlyph, _ title: LocalizedStringKey, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Glyph(glyph).frame(width: 60, height: 60).background(Color.kPanel, in: .circle).overlay { Circle().stroke(Color.kLine) }
        }
        .buttonStyle(.plain)
        .accessibilityLabel(title)
    }

    private func stop() {
        Task {
            let id = await recorder.stop()
            model.sheet = nil
            if let id { model.openNote(id) }
        }
    }
}

/// The microphone as a row of pixels, in columns of the Knode grid.
private struct LevelMeter: View {
    var recorder: RecordingModel
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private let rows = 9

    /// With Reduce Motion the row stays in its place, and only its height follows the voice.
    private var shown: [Float] {
        let levels = recorder.levels
        guard recorder.phase == .recording else { return levels.map { _ in 0 } }
        guard reduceMotion else { return levels }
        let recent = levels.suffix(12)
        return levels.map { _ in recent.reduce(0, +) / Float(recent.count) }
    }

    var body: some View {
        Canvas { [levels = shown] context, size in
            let step = size.width / CGFloat(levels.count)
            let cell = step * 0.72
            for (column, level) in levels.enumerated() {
                let lit = max(1, Int((Float(rows) * level).rounded()))
                for row in 0..<rows where abs(row - rows / 2) <= lit / 2 {
                    let rect = CGRect(x: CGFloat(column) * step, y: size.height / 2 + CGFloat(row - rows / 2) * step - cell / 2, width: cell, height: cell)
                    context.fill(Path(rect), with: .color(level > 0.02 ? .kBrand : .kLine))
                }
            }
        }
        .frame(maxWidth: 420)
        .frame(height: 90)
        .accessibilityHidden(true)
    }
}

/// The red bar over every screen while something is recorded, and the quieter one while it is
/// turned into text.
struct RecordingBar: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let recorder = model.recorder
        if recorder.phase != .idle {
            Button { model.sheet = .record } label: {
                HStack(spacing: 10) {
                    switch recorder.phase {
                    case .recording: Circle().fill(Color.kOnRecording).frame(width: 8, height: 8)
                    case .saving: ProgressView().tint(Color.kOnRecording).controlSize(.small)
                    default: Glyph(.pause, points: 14, beside: .subheadline).accessibilityHidden(true)
                    }
                    Text(status(recorder)).lineLimit(2)
                    Spacer()
                    RecordedTime(recorder: recorder)
                }
                .font(KFont.text(.subheadline, .semibold))
                .foregroundStyle(Color.kOnRecording)
                .padding(.horizontal, 20)
                .frame(minHeight: 44)
                .background(Color.kRecording)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityHint("Opens the recording")
            .accessibilityIdentifier("recording-bar")
        } else if let job = recorder.transcribing {
            HStack(spacing: 10) {
                ProgressView(value: job.progress).tint(Color.kBrand).frame(width: 80)
                Text("Writing down what was said")
                Spacer()
            }
            .kMeta(.subheadline)
            .padding(.horizontal, 20)
            .frame(minHeight: 32)
            .accessibilityElement(children: .combine)
        }
    }

    private func status(_ recorder: RecordingModel) -> LocalizedStringKey {
        switch recorder.phase {
        case .saving: "Saving"
        case .paused: recorder.wasInterrupted ? "Paused by a call or another app" : "Recording paused"
        default: "Recording"
        }
    }
}

/// The time recorded. It changes many times a second, and so does the meter: each is a view of its
/// own, so the screens around them are not laid out again with them.
private struct RecordedTime: View {
    var recorder: RecordingModel

    var body: some View {
        let time = Duration.seconds(recorder.elapsed)
        Text(time, format: recorder.elapsed < 3600 ? .time(pattern: .minuteSecond) : .time(pattern: .hourMinuteSecond))
            .monospacedDigit()
            .accessibilityLabel("Recorded")
            .accessibilityValue(Text(time, format: .units(allowed: [.hours, .minutes, .seconds], width: .wide)))
            .accessibilityAddTraits(.updatesFrequently)
    }
}
