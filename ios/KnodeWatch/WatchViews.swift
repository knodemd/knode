import SwiftUI

struct WatchRootView: View {
    @Environment(WatchRecorder.self) private var recorder

    var body: some View {
        if recorder.phase != .idle {
            LiveView()
        } else if recorder.hasConsent {
            NavigationStack { HomeView() }
        } else {
            ConsentView()
        }
    }
}

private struct ConsentView: View {
    @Environment(WatchRecorder.self) private var recorder

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                Text("Ask everyone first").font(.headline)
                Text("In some places everyone must agree before a conversation is recorded. You are responsible for asking them.")
                Text("Nothing is recorded unless you start it. Your iPhone turns it into text, and nothing is sent anywhere else.")
                    .foregroundStyle(.secondary)
                Button("I Understand") { recorder.consent() }
                    .buttonStyle(.borderedProminent)
                    .padding(.top, 6)
                    .accessibilityIdentifier("consent")
            }
            .font(.footnote)
        }
    }
}

private struct HomeView: View {
    @Environment(WatchRecorder.self) private var recorder
    @Environment(WatchOutbox.self) private var outbox

    var body: some View {
        @Bindable var outbox = outbox
        List {
            if let problem = recorder.problem { ProblemRow(problem: problem) }
            RecordButton(title: "Voice note", symbol: "mic.fill", kind: .voiceNote)
            RecordButton(title: "Conversation", symbol: "person.2.fill", kind: .meeting)
            if let destination = outbox.destination, !destination.projects.isEmpty {
                Picker("Project", selection: $outbox.project) {
                    Text("None").tag(String?.none)
                    ForEach(destination.projects) { Text($0.title).tag(String?.some($0.id)) }
                }
                .pickerStyle(.navigationLink)
            }
            if !outbox.waiting.isEmpty {
                Section {
                    ForEach(outbox.waiting) { item in WaitingRow(item: item) }
                } header: {
                    Text("Waiting for your iPhone")
                } footer: {
                    Text("They go by themselves when your iPhone is near.")
                }
            }
            if !outbox.delivered.isEmpty {
                Section("On your iPhone") {
                    ForEach(outbox.delivered) { recording in
                        Label(recording.title, systemImage: "checkmark").font(.footnote).foregroundStyle(.secondary)
                    }
                }
            }
        }
        .navigationTitle("Knode")
    }
}

private struct RecordButton: View {
    @Environment(WatchRecorder.self) private var recorder
    var title: LocalizedStringKey
    var symbol: String
    var kind: WatchLink.Kind

    var body: some View {
        Button { Task { await recorder.start(kind) } } label: {
            Label { Text(title).font(.headline) } icon: { Image(systemName: symbol).foregroundStyle(.red) }
                .frame(minHeight: 44)
        }
        .accessibilityHint("Starts recording")
        .accessibilityIdentifier("record-\(kind.rawValue)")
    }
}

private struct WaitingRow: View {
    @Environment(WatchOutbox.self) private var outbox
    @State private var deleting = false
    var item: WatchOutbox.Item

    var body: some View {
        Label(item.recording.title, systemImage: "arrow.up.circle")
            .font(.footnote)
            .swipeActions { Button("Delete", systemImage: "trash") { deleting = true }.tint(.red) }
            .confirmationDialog("Delete this recording?", isPresented: $deleting) {
                Button("Delete", role: .destructive) { outbox.discard(item.id) }
            } message: { Text("It is not on your iPhone yet.") }
    }
}

private struct ProblemRow: View {
    var problem: WatchRecorder.Problem

    var body: some View {
        Label {
            switch problem {
            case .noPermission: Text("Knode needs the microphone. Turn it on in Settings > Privacy & Security > Microphone.")
            case .cannotRecord: Text("The recording stopped, because the microphone or the storage failed. What was recorded is kept.")
            }
        } icon: { Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.yellow) }
        .font(.footnote)
    }
}

private struct LiveView: View {
    @Environment(WatchRecorder.self) private var recorder
    @Environment(WatchOutbox.self) private var outbox
    @State private var discarding = false

    var body: some View {
        VStack(spacing: 8) {
            HStack(spacing: 6) {
                Circle().fill(.red).frame(width: 8, height: 8).opacity(recorder.phase == .recording ? 1 : 0.3)
                Text(recorder.phase == .recording ? "Recording" : "Paused")
            }
            .font(.footnote)
            TimelineView(.periodic(from: .now, by: 1)) { context in
                Text(Duration.seconds(recorder.elapsed(at: context.date).rounded(.down)), format: .time(pattern: recorder.elapsed(at: context.date) < 3600 ? .minuteSecond : .hourMinuteSecond))
                    .font(.system(size: 44, weight: .medium, design: .rounded))
                    .monospacedDigit()
                    .minimumScaleFactor(0.5).lineLimit(1)
            }
            if let project { Text(project).font(.footnote).foregroundStyle(.secondary).lineLimit(1) }
            Spacer(minLength: 0)
            HStack(spacing: 10) {
                RoundButton(label: "Discard", symbol: "trash") { discarding = true }
                RoundButton(label: "Stop and save", symbol: "stop.fill", tint: .red, size: 60) { recorder.stop() }
                    .accessibilityIdentifier("stop")
                if recorder.phase == .recording {
                    RoundButton(label: "Pause", symbol: "pause.fill") { recorder.pause() }
                } else {
                    RoundButton(label: "Resume", symbol: "record.circle") { recorder.resume() }
                }
            }
        }
        .padding(.top, 4)
        .confirmationDialog("Discard this recording?", isPresented: $discarding) {
            Button("Discard", role: .destructive) { recorder.discard() }
        } message: { Text("What was recorded is lost.") }
    }

    private var project: String? {
        outbox.destination?.projects.first { $0.id == recorder.recording?.project }?.title
    }
}

private struct RoundButton: View {
    var label: LocalizedStringKey
    var symbol: String
    var tint: Color = .gray
    var size: CGFloat = 44
    var action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol).font(.system(size: size * 0.4, weight: .semibold)).frame(width: size, height: size)
        }
        .buttonStyle(.plain)
        .background(tint.opacity(tint == .gray ? 0.3 : 1), in: .circle)
        .accessibilityLabel(label)
    }
}
