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
    @State private var better = true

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
            switch model.recorder.speech.state {
            case .missing, .failed:
                Section {
                    Toggle("Better transcripts", isOn: $better)
                    if better { SpeechMobileData() }
                } footer: {
                    Text("Starting also downloads the transcription models, once: \(model.recorder.speech.size) from huggingface.co. They make far fewer mistakes and tell the voices apart. What is said never leaves this device.")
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
        .onAppear { if space.isEmpty { space = model.canWrite ? model.space.id : model.spaces.first { model.sync.canWrite(in: $0.id) }?.id ?? "" } }
        .task(id: space) {
            project = ""
            guard let chosen = model.spaces.first(where: { $0.id == space }) else { return }
            let store = chosen.id == model.space.id ? model.store : model.library.store(for: chosen)
            projects = (try? await store.projects()) ?? []
            if chosen.id != model.space.id { await store.release() }
            if case .project(let id, _)? = model.section, projects.contains(where: { $0.id == id }) { project = id }
        }
    }

    private var defaultTitle: String {
        let when = Date.now.formatted(.dateTime.day().month().hour().minute())
        return kind == .meeting ? String(localized: "Meeting, \(when)") : String(localized: "Voice note, \(when)")
    }

    private func start() {
        guard let chosen = model.spaces.first(where: { $0.id == space }) else { return }
        starting = true
        let name = title.trimmingCharacters(in: .whitespaces)
        Task {
            defer { starting = false }
            do {
                try await model.recorder.start(kind, title: name.isEmpty ? defaultTitle : name, in: chosen, project: project.isEmpty ? nil : project)
                if better, model.recorder.speech.state != .ready { model.recorder.getSpeechModels() }
            } catch {
                model.sheet = nil
                model.show(error)
            }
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
        VStack(spacing: 28) {
            Spacer()
            HStack(spacing: 10) {
                Circle().fill(Color.kDanger).frame(width: 10, height: 10).opacity(recorder.phase == .recording ? 1 : 0.3)
                Text(status)
            }
            .font(KFont.text(.body, .medium))
            Text(Duration.seconds(recorder.elapsed), format: .time(pattern: .minuteSecond))
                .font(KFont.display(56))
                .monospacedDigit()
                .minimumScaleFactor(0.5).lineLimit(1)
                .accessibilityLabel("Recorded")
                .accessibilityValue(Text(Duration.seconds(recorder.elapsed), format: .units(allowed: [.minutes, .seconds], width: .wide)))
            LevelMeter(levels: recorder.levels)
            if recorder.wasInterrupted {
                Text("Another app took the microphone. What you recorded is safe.")
                    .font(KFont.text(.subheadline)).foregroundStyle(Color.kMuted).multilineTextAlignment(.center)
            }
            Spacer()
            if recorder.phase == .saving {
                ProgressView().frame(height: 76)
            } else {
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
                        round(.play, "Continue") { recorder.resume() }
                    } else {
                        round(.pause, "Pause") { recorder.pause() }
                    }
                }
            }
        }
        .padding(24)
        .padding(.bottom, 16)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .confirmationDialog("Discard this recording?", isPresented: $discarding, titleVisibility: .visible) {
            Button("Discard", role: .destructive) { recorder.discard(); model.sheet = nil }
        } message: { Text("What you recorded is not kept anywhere.") }
    }

    private var status: String {
        switch recorder.phase {
        case .paused: String(localized: "Paused")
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
    var levels: [Float]
    private let rows = 9

    var body: some View {
        Canvas { context, size in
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
        if recorder.isRecording {
            Button { model.sheet = .record } label: {
                HStack(spacing: 10) {
                    Circle().fill(Color.kOnRecording).frame(width: 8, height: 8).opacity(recorder.phase == .recording ? 1 : 0.4)
                    Text(recorder.phase == .paused ? "Recording paused" : "Recording")
                    Spacer()
                    Text(Duration.seconds(recorder.elapsed), format: .time(pattern: .minuteSecond)).monospacedDigit()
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
}
