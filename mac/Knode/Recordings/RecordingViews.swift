import AppKit
import SwiftUI

enum RecordingText {
    static func elapsed(_ seconds: Int) -> String {
        let hours = seconds / 3600
        let minutes = seconds / 60 % 60
        let rest = seconds % 60
        return hours > 0 ? String(format: "%d:%02d:%02d", hours, minutes, rest) : String(format: "%d:%02d", minutes, rest)
    }

    static func title(of mode: RecordingMode) -> String {
        switch mode {
        case .online: String(localized: "Record Meeting")
        case .inPerson: String(localized: "Record In Person")
        }
    }

    static func explanation(of mode: RecordingMode) -> String {
        switch mode {
        case .online: String(localized: "Records the sound of this Mac (everyone on the call) and your microphone (you), as two tracks.")
        case .inPerson: String(localized: "Records your microphone: everyone in the room.")
        }
    }
}

/// The recording part of the menu bar panel: the two ways to start, or while recording the red
/// indicator, the time, pause and stop.
struct RecordingMenuSection: View {
    let controller: RecordingController
    let processor: RecordingsProcessor
    @Environment(\.openWindow) private var openWindow
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            KSectionLabel(String(localized: "Meetings"))
            switch controller.phase {
            case .recording:
                HStack(spacing: KSpace.x2) {
                    RecordingDot(paused: controller.isPaused)
                    Text(controller.isPaused ? String(localized: "Paused") : String(localized: "Recording")).font(KFont.ui(13, .semibold))
                    Text(RecordingText.elapsed(controller.elapsedSeconds)).font(KFont.mono(12)).foregroundStyle(theme.muted)
                    Spacer(minLength: KSpace.x2)
                    KIconButton(controller.isPaused ? .forward : .hide, title: controller.isPaused ? String(localized: "Resume") : String(localized: "Pause"), size: .small) {
                        controller.isPaused ? controller.resume() : controller.pause()
                    }
                    KButton(String(localized: "Stop"), icon: .done, kind: .primary, size: .small) {
                        controller.stop()
                        show()
                    }
                }
                .padding(.horizontal, KSpace.x1)
                .accessibilityElement(children: .contain)
                .accessibilityLabel("Recording, \(RecordingText.elapsed(controller.elapsedSeconds))")
                if let notice = RecordingStatusText.live(controller) {
                    Text(notice).font(KFont.ui(11)).foregroundStyle(theme.muted).lineLimit(2)
                        .padding(.horizontal, KSpace.x1)
                }
            case .saving, .transcribing, .summarising:
                KRow(action: show) {
                    KSpinner()
                    Text(RecordingStatusText.processing(controller.phase)).font(KFont.ui(13)).lineLimit(1)
                }
                .padding(.horizontal, -KSpace.x1)
            default:
                VStack(spacing: 1) {
                    KRow(action: { request(.online(.allApps)) }) {
                        KIcon(.people, size: .sm)
                        Text("Record Meeting…").font(KFont.ui(13))
                    }
                    KRow(action: { request(.inPerson) }) {
                        KIcon(.chat, size: .sm)
                        Text("Record In Person…").font(KFont.ui(13))
                    }
                }
                .padding(.horizontal, -KSpace.x1)
            }
            if !controller.isProcessing, let job = processor.current {
                // A recording the app did not just make, such as a voice memo.
                HStack(spacing: KSpace.x2) {
                    KSpinner()
                    Text(RecordingStatusText.job(job)).font(KFont.ui(12)).foregroundStyle(theme.muted).lineLimit(1)
                }
                .padding(.horizontal, KSpace.x1)
                .kTooltip(job.title)
            }
            if processor.isPaused {
                HStack(spacing: KSpace.x2) {
                    KIcon(.pause, size: .xs, color: theme.muted)
                    Text(RecordingStatusText.paused).font(KFont.ui(12)).foregroundStyle(theme.muted).lineLimit(1)
                    Spacer(minLength: KSpace.x2)
                    KButton(String(localized: "Resume"), size: .small) { processor.resume() }
                }
                .padding(.horizontal, KSpace.x1)
            }
            ForEach(processor.failures) { failure in
                RecordingFailureRow(failure: failure, processor: processor)
            }
            ForEach(controller.unsaved) { item in
                UnsavedRecordingRow(item: item, controller: controller)
            }
        }
    }

    private func request(_ mode: RecordingMode) {
        controller.begin(mode)
        show()
    }

    private func show() {
        RecordingWindow.show(openWindow)
    }
}

/// A recording whose transcript or minutes failed, with Retry.
struct RecordingFailureRow: View {
    let failure: RecordingsProcessor.Failure
    let processor: RecordingsProcessor
    @State private var retrying = false
    @State private var error: String?
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x1) {
            HStack(spacing: KSpace.x2) {
                KIcon(.warning, size: .xs, color: theme.danger)
                VStack(alignment: .leading, spacing: 2) {
                    Text(failure.title).font(KFont.ui(12, .semibold)).lineLimit(1)
                    Text(RecordingStatusText.failure(failure)).font(KFont.ui(11)).foregroundStyle(theme.muted).lineLimit(2)
                }
                Spacer(minLength: KSpace.x2)
                KButton(String(localized: "Retry"), size: .small) { retry() }
                    .disabled(retrying)
            }
            if let error { KErrorText(error) }
        }
        .padding(.horizontal, KSpace.x1)
        .kTooltip(failure.message)
    }

    private func retry() {
        retrying = true
        Task {
            do {
                try await processor.retry(failure)
                error = nil
            } catch {
                self.error = error.localizedDescription
            }
            retrying = false
        }
    }
}

/// A finished recording its space does not hold yet, with Save Again, Show in Finder and Delete,
/// which asks first, in the row.
private struct UnsavedRecordingRow: View {
    let item: UnsavedRecording
    let controller: RecordingController
    @State private var confirmingDelete = false
    @State private var error: String?
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x1) {
            HStack(spacing: KSpace.x2) {
                KIcon(.warning, size: .xs, color: theme.danger)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Unsaved recording").font(KFont.ui(12, .semibold)).lineLimit(1)
                    Text(RecordingStatusText.unsaved(item)).font(KFont.ui(11)).foregroundStyle(theme.muted).lineLimit(2)
                }
                Spacer(minLength: 0)
            }
            if confirmingDelete {
                HStack(spacing: KSpace.x2) {
                    Text("Delete its audio for good?").font(KFont.ui(11)).foregroundStyle(theme.danger)
                    Spacer(minLength: KSpace.x2)
                    KButton(String(localized: "Cancel"), size: .small) { confirmingDelete = false }
                    KButton(String(localized: "Delete"), kind: .destructive, size: .small) { delete() }
                }
            } else {
                HStack(spacing: KSpace.x2) {
                    Spacer(minLength: 0)
                    KButton(String(localized: "Save Again"), size: .small) { saveAgain() }
                        .disabled(controller.resaving.contains(item.id))
                    KButton(String(localized: "Show in Finder"), size: .small) {
                        NSWorkspace.shared.activateFileViewerSelecting([item.folder])
                    }
                    KButton(String(localized: "Delete"), kind: .destructive, size: .small) { confirmingDelete = true }
                        .disabled(controller.resaving.contains(item.id))
                }
            }
            if let error { KErrorText(error) }
        }
        .padding(.horizontal, KSpace.x1)
        .kTooltip(item.error)
    }

    private func saveAgain() {
        error = nil
        Task { error = await controller.saveAgain(item) }
    }

    private func delete() {
        do {
            try controller.deleteUnsaved(item)
        } catch {
            self.error = error.localizedDescription
        }
        confirmingDelete = false
    }
}

/// The red dot shown for as long as a recording runs.
struct RecordingDot: View {
    var paused = false
    @Environment(\.kTheme) private var theme

    var body: some View {
        Circle()
            .fill(paused ? theme.muted : theme.danger)
            .frame(width: 8, height: 8)
            .accessibilityHidden(true)
    }
}

enum RecordingStatusText {
    static func processing(_ phase: RecordingController.Phase) -> String {
        switch phase {
        case .saving: String(localized: "Saving the recording")
        case .transcribing(let progress): String(localized: "Transcribing on this Mac, \(Int(progress * 100))%")
        case .summarising(let progress): String(localized: "Writing the minutes on this Mac, \(Int(progress * 100))%")
        default: ""
        }
    }

    /// A line about the recording running now: the microphone changed, or how soon it stops by
    /// itself at the longest a space keeps.
    @MainActor static func live(_ controller: RecordingController) -> String? {
        if let notice = controller.notice { return notice }
        if controller.isNearLimit {
            return String(localized: "It stops and saves in about \(controller.minutesToLimit) min. You can start another one.")
        }
        return nil
    }

    static func unsaved(_ item: UnsavedRecording) -> String {
        let recording = item.recording
        let seconds = Int(recording.duration.components.seconds)
        let parts = [
            [recording.target.spaceName, recording.target.projectTitle].compactMap { $0 }.joined(separator: " / "),
            recording.startedAt.formatted(date: .abbreviated, time: .shortened),
            RecordingText.elapsed(seconds),
        ]
        let summary = parts.joined(separator: ", ")
        return item.error.map { "\(summary). \($0)" } ?? summary
    }

    static let paused = String(localized: "Transcription is paused")

    static func job(_ job: RecordingsProcessor.Job) -> String {
        switch job.step {
        case .transcribing: String(localized: "Transcribing \(job.title), \(Int(job.progress * 100))%")
        case .summarising: String(localized: "Writing minutes for \(job.title), \(Int(job.progress * 100))%")
        }
    }

    static func failure(_ failure: RecordingsProcessor.Failure) -> String {
        switch failure.stage {
        case .transcript: String(localized: "Transcript failed: \(failure.message)")
        case .summary: String(localized: "Minutes failed: \(failure.message)")
        }
    }
}

/// The window of a recording: the consent explanation the first time, where it goes, the
/// recording itself, then its transcription and minutes.
struct RecordingWindow: View {
    static let id = "recording"
    @Environment(RecordingController.self) private var controller
    @Environment(\.dismissWindow) private var dismissWindow

    var body: some View {
        KSheetSurface(width: 440) {
            switch controller.phase {
            case .idle:
                KSheetTitle(kicker: String(localized: "Meetings"), title: String(localized: "Nothing is being recorded"), message: String(localized: "Start one from the Record menu, or with Record in the Knode window."), close: close)
            case .consentNeeded(let mode):
                RecordingConsentView(mode: mode)
            case .choosingTarget(let mode):
                RecordingTargetView(mode: mode)
            case .recording(let mode, let target):
                RecordingLiveView(mode: mode, target: target)
            case .saving, .transcribing, .summarising:
                RecordingProcessingView()
            case .done(let note):
                if controller.continuation != nil {
                    KSheetTitle(kicker: String(localized: "Meetings"), title: String(localized: "Recording saved"), message: note, close: close)
                    HStack {
                        Spacer()
                        KButton(String(localized: "Done")) { close() }
                        KButton(String(localized: "Record Again"), icon: .add, kind: .primary) { Task { await controller.recordAgain() } }
                    }
                } else {
                    KSheetTitle(kicker: String(localized: "Meetings"), title: String(localized: "Recording saved"), message: String(localized: "The full transcript is kept, and the minutes sit next to it."), close: close)
                    if let note { KBanner(.warning, title: String(localized: "No minutes"), message: note) }
                    HStack { Spacer(); KButton(String(localized: "Done"), kind: .primary) { close() } }
                }
            case .failed(let message):
                KSheetTitle(kicker: String(localized: "Meetings"), title: String(localized: "The recording failed"), close: close)
                KErrorText(message)
                HStack { Spacer(); KButton(String(localized: "Close"), kind: .primary) { close() } }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    private func close() {
        controller.cancelRequest()
        controller.dismiss()
        dismissWindow(id: Self.id)
    }
}

/// The first-run explanation: recording people may need their consent.
private struct RecordingConsentView: View {
    let mode: RecordingMode
    @Environment(RecordingController.self) private var controller

    var body: some View {
        KSheetTitle(kicker: String(localized: "Before you record"), title: String(localized: "Ask everyone first"), message: nil, close: controller.cancelRequest)
        VStack(alignment: .leading, spacing: KSpace.x4) {
            KSettingRow(String(localized: "Everyone has to agree"), detail: String(localized: "In some places the law requires it. Asking them is up to you."), symbol: .glyph(.people)) { EmptyView() }
            KSettingRow(String(localized: "Only when you start it"), detail: String(localized: "A red dot shows in the menu bar while it records."), symbol: .glyph(.record)) { EmptyView() }
            KSettingRow(String(localized: "Written on this Mac"), detail: String(localized: "The audio, the transcript and the minutes go into the space you choose. If you sync or share it, they go with it."), symbol: .glyph(.private)) { EmptyView() }
        }
        HStack {
            Spacer()
            KButton(String(localized: "Cancel")) { controller.cancelRequest() }
            KButton(String(localized: "I Understand"), kind: .primary) { controller.acknowledgeConsent() }
        }
    }
}

/// Where the recording goes: a space and, optionally, a project in it.
private struct RecordingTargetView: View {
    let mode: RecordingMode
    @Environment(RecordingController.self) private var controller
    @Environment(AppModel.self) private var model
    @State private var space: URL?
    @State private var project: Node.ID?
    @State private var event: CalendarEventSummary?
    @State private var projects: [ProjectSummary] = []
    @State private var starting = false
    @State private var minutes = true
    @State private var minutesLoaded = false
    @State private var minutesError: String?
    @Environment(SpeechModelStore.self) private var speechModels
    @State private var better = false
    @State private var voices = true

    private var spaces: [SpaceItem] {
        model.writableSpaces
    }

    var body: some View {
        KSheetTitle(kicker: String(localized: "Meetings"), title: RecordingText.title(of: mode), message: RecordingText.explanation(of: mode), close: controller.cancelRequest)
        if spaces.isEmpty {
            KExplanation(String(localized: "Create or open a space first: the recording goes into one."))
        } else {
            VStack(alignment: .leading, spacing: KSpace.x3) {
                KSettingRow(String(localized: "Space")) {
                    KDropdown(selection: $space, options: spaces.map { item in KOption(Optional(item.url), item.icon.map { "\($0) \(item.name)" } ?? item.name) })
                        .frame(width: 220)
                }
                KSettingRow(String(localized: "Project"), detail: String(localized: "Optional")) {
                    KDropdown(selection: $project, options: [KOption(nil, String(localized: "None"))] + projects.map { KOption(Optional($0.id), $0.title) })
                        .frame(width: 220)
                }
                RecordingEventRow(space: space, event: $event)
                VStack(alignment: .leading, spacing: KSpace.x1) {
                    KToggle(String(localized: "Write minutes"), isOn: Binding(get: { minutes }, set: { setMinutes($0) }))
                        .disabled(!minutesLoaded)
                    KExplanation(String(localized: "For every recording in this space. The full transcript is always kept."), size: 12)
                    if let minutesError { KErrorText(minutesError) }
                }
                if let small = speechModels.voices, small.state != .ready {
                    VStack(alignment: .leading, spacing: KSpace.x1) {
                        KToggle(String(localized: "Tell voices apart"), isOn: $voices).disabled(small.isBusy)
                        KExplanation(String(localized: "Who says what in the transcript. It downloads \(small.model.size.formatted(.byteCount(style: .file))), once, from huggingface.co."), size: 12)
                    }
                }
                if speechModels.state != .ready {
                    VStack(alignment: .leading, spacing: KSpace.x1) {
                        KToggle(String(localized: "Better transcripts"), isOn: $better).disabled(speechModels.isBusy)
                        KExplanation(betterDetail, size: 12)
                    }
                }
            }
            RecordingNoticeView()
        }
        HStack {
            Spacer()
            KButton(String(localized: "Cancel")) { controller.cancelRequest() }
            KButton(String(localized: "Start Recording"), icon: .add, kind: .primary) { start() }
                .disabled(space == nil || starting)
        }
        .task {
            if space == nil {
                space = model.selectedSpaceURL.flatMap { url in spaces.first { $0.url == url }?.url } ?? spaces.first?.url
            }
        }
        .task(id: space) {
            project = nil
            projects = []
            minutesLoaded = false
            minutesError = nil
            guard let space else { return }
            minutes = await model.recordingSummaries(inSpaceAt: space)
            minutesLoaded = true
            projects = await model.projects(inSpaceAt: space)
        }
    }

    private var betterDetail: String {
        let size = speechModels.model.size.formatted(.byteCount(style: .file))
        if case .downloading(let value) = speechModels.state { return String(localized: "Downloading \(size) from huggingface.co, \(Int(value * 100))%") }
        return String(localized: "Fewer mistakes, for who records often. It downloads \(size), once, from huggingface.co. Without it, Apple’s speech recognition writes them.")
    }

    /// Writes `recordings.summaries` of the chosen space at once, as the capture switch does.
    private func setMinutes(_ on: Bool) {
        guard let space else { return }
        let before = minutes
        minutes = on
        minutesError = nil
        Task {
            do {
                try await model.setRecordingSummaries(on, inSpaceAt: space)
            } catch {
                minutes = before
                minutesError = error.localizedDescription
            }
        }
    }

    private func start() {
        guard let space, let item = spaces.first(where: { $0.url == space }) else { return }
        let chosen = projects.first { $0.id == project }
        starting = true
        if voices { speechModels.voices?.download() }
        if better { speechModels.download() }
        Task {
            await controller.start(target: RecordingTarget(
                spaceURL: space, spaceName: item.name, projectID: chosen?.id, projectTitle: chosen?.title,
                eventID: event?.id, eventTitle: event?.title
            ))
            starting = false
        }
    }
}

/// The notice to post in the meeting's chat, with a button that copies it.
private struct RecordingNoticeView: View {
    @State private var copied = false
    @Environment(\.kTheme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: KSpace.x2) {
            KSectionLabel(String(localized: "Notice for the meeting chat"))
            HStack(alignment: .top, spacing: KSpace.x2) {
                Text(RecordingController.notice)
                    .font(KFont.ui(12))
                    .foregroundStyle(theme.fg)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: KSpace.x2)
                KIconButton(copied ? .done : .copy, title: copied ? String(localized: "Copied") : String(localized: "Copy Notice"), size: .small) {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(RecordingController.notice, forType: .string)
                    copied = true
                }
            }
            .padding(KSpace.x3)
            .background(RoundedRectangle(cornerRadius: KRadius.control, style: .continuous).fill(theme.hoverFill))
        }
    }
}

/// The recording as it runs: the red dot, the time, the input level, pause and stop.
private struct RecordingLiveView: View {
    let mode: RecordingMode
    let target: RecordingTarget
    @Environment(RecordingController.self) private var controller
    @Environment(\.kTheme) private var theme

    var body: some View {
        HStack(spacing: KSpace.x3) {
            RecordingDot(paused: controller.isPaused)
            VStack(alignment: .leading, spacing: 2) {
                Text(controller.isPaused ? String(localized: "Paused") : String(localized: "Recording")).font(KFont.ui(17, .semibold))
                Text([target.spaceName, target.projectTitle].compactMap { $0 }.joined(separator: " / ")).font(KFont.ui(12)).foregroundStyle(theme.muted)
            }
            Spacer()
            Text(RecordingText.elapsed(controller.elapsedSeconds)).font(KFont.mono(20)).monospacedDigit()
        }
        TimelineView(.periodic(from: .now, by: 0.1)) { _ in
            KProgress(value: Double(controller.level))
        }
        .accessibilityLabel("Input level")
        if let notice = controller.notice {
            KBanner(.info, title: notice)
        } else if controller.isNearLimit, let line = RecordingStatusText.live(controller) {
            KBanner(.warning, title: String(localized: "Close to the limit"), message: line)
        }
        RecordingNoticeView()
        HStack {
            KButton(String(localized: "Discard"), kind: .destructive) { controller.discard() }
            Spacer()
            KButton(controller.isPaused ? String(localized: "Resume") : String(localized: "Pause")) {
                controller.isPaused ? controller.resume() : controller.pause()
            }
            KButton(String(localized: "Stop"), icon: .done, kind: .primary) { controller.stop() }
        }
    }
}

private struct RecordingProcessingView: View {
    @Environment(RecordingController.self) private var controller

    var body: some View {
        KSheetHeader(kicker: String(localized: "Meetings"), title: String(localized: "Saving the meeting"), message: String(localized: "Everything runs on this Mac. You can close this window; it goes on in the background."))
        VStack(alignment: .leading, spacing: KSpace.x2) {
            KExplanation(RecordingStatusText.processing(controller.phase), size: 13)
            KProgress(value: progress)
        }
        HStack {
            Spacer()
            KButton(String(localized: "Cancel")) { controller.cancelProcessing() }
                .disabled(!controller.canCancelProcessing)
                .kTooltip(controller.isSaving ? String(localized: "Saving cannot be interrupted") : nil)
        }
    }

    private var progress: Double? {
        switch controller.phase {
        case .transcribing(let value), .summarising(let value): value
        default: nil
        }
    }
}
