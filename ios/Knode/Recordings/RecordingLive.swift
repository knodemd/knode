import ActivityKit
import Foundation
import os

/// The Live Activities of the system, behind a protocol the tests replace.
@MainActor
protocol RecordingActivities {
    /// Whether the person lets Knode show them.
    var isAllowed: Bool { get }
    /// The recordings that have one now, with those of an app that was ended.
    var shown: [String] { get }
    func start(_ attributes: RecordingAttributes, _ state: RecordingAttributes.ContentState, until: Date?) throws
    /// `alerts` lights the screen up and sounds, once.
    func update(_ recording: String, _ state: RecordingAttributes.ContentState, until: Date?, alerts: Bool) async
    /// Leaves its last state on the Lock Screen for a while. Without one it goes at once.
    func end(_ recording: String, _ state: RecordingAttributes.ContentState?, after: TimeInterval) async
    /// The same, before it returns: for an app that is being closed.
    func endNow(_ recording: String, _ state: RecordingAttributes.ContentState, after: TimeInterval)
}

struct SystemActivities: RecordingActivities {
    var isAllowed: Bool { ActivityAuthorizationInfo().areActivitiesEnabled }
    var shown: [String] { Activity<RecordingAttributes>.activities.map(\.attributes.recording) }

    func start(_ attributes: RecordingAttributes, _ state: RecordingAttributes.ContentState, until: Date?) throws {
        _ = try Activity.request(attributes: attributes, content: ActivityContent(state: state, staleDate: until, relevanceScore: 100))
    }

    func update(_ recording: String, _ state: RecordingAttributes.ContentState, until: Date?, alerts: Bool) async {
        let alert = alerts ? AlertConfiguration(
            title: "Recording paused", body: "A call or another app has the microphone. What you recorded is safe.", sound: .default
        ) : nil
        await Self.update(recording, ActivityContent(state: state, staleDate: until, relevanceScore: 100), alert)
    }

    func end(_ recording: String, _ state: RecordingAttributes.ContentState?, after: TimeInterval) async {
        await Self.end(recording, state, after: after)
    }

    func endNow(_ recording: String, _ state: RecordingAttributes.ContentState, after: TimeInterval) {
        let done = DispatchSemaphore(value: 0)
        Task.detached {
            await Self.end(recording, state, after: after)
            done.signal()
        }
        _ = done.wait(timeout: .now() + 2)
    }

    // An activity cannot go from one actor to another: it is found where it is used.
    @concurrent private nonisolated static func update(_ recording: String, _ content: ActivityContent<RecordingAttributes.ContentState>, _ alert: AlertConfiguration?) async {
        for activity in Activity<RecordingAttributes>.activities where activity.attributes.recording == recording {
            await activity.update(content, alertConfiguration: alert)
        }
    }

    @concurrent private nonisolated static func end(_ recording: String, _ state: RecordingAttributes.ContentState?, after: TimeInterval) async {
        for activity in Activity<RecordingAttributes>.activities where activity.attributes.recording == recording {
            await activity.end(state.map { ActivityContent(state: $0, staleDate: nil) }, dismissalPolicy: state == nil ? .immediate : .after(.now + after))
        }
    }
}

/// What the Live Activity of the recording says, from the start to the note it becomes. Without
/// Live Activities it does nothing, and recording goes on the same.
@MainActor
final class RecordingLive {
    typealias State = RecordingAttributes.ContentState

    /// How long it may go without word from the app before it stops saying that it records.
    static let patience: TimeInterval = 180
    /// How long "Saved" stays: in the Dynamic Island, which an activity leaves when it ends, and on
    /// the Lock Screen after that.
    static let goodbye: (island: Duration, lockScreen: TimeInterval) = (.seconds(3), 6)
    /// How long it stays when there is something for the person to do.
    private static let reminder: TimeInterval = 3600

    private let activities: any RecordingActivities
    private let pause: Duration
    /// The recording it shows, and what it says.
    private(set) var recording: String?
    private(set) var state: State?
    /// The changes go out one after another, so an old one never comes last.
    private var last: Task<Void, Never>?
    private var goodbye: Task<Void, Never>?
    private var toldAt = Date.distantPast

    init(activities: any RecordingActivities = SystemActivities(), goodbye: Duration = RecordingLive.goodbye.island) {
        self.activities = activities
        pause = goodbye
    }

    var isAllowed: Bool { activities.isAllowed }
    /// Whether the person sees the recording outside the app: they may have taken it away.
    var isShown: Bool { recording.map(activities.shown.contains) ?? false }

    /// What it said last is out.
    func told() async { await last?.value }

    /// The same, and a goodbye is over.
    func settled() async {
        await last?.value
        await goodbye?.value
    }

    @discardableResult
    func start(_ recording: String, _ kind: RecordingAttributes.Kind, title: String) -> Bool {
        // One that is still becoming text is in its space: it says goodbye for the new one.
        saved(hasText: false)
        guard activities.isAllowed else { return false }
        let state = State(step: .recording, seconds: 0, clock: .now)
        do {
            // The attributes and the state go in 4 KB at most.
            try activities.start(RecordingAttributes(recording: recording, kind: kind, title: String(title.prefix(200))), state, until: .now + Self.patience)
        } catch {
            Logger(subsystem: "md.knode.Knode", category: "recording").error("No Live Activity: \(error.localizedDescription)")
            return false
        }
        self.recording = recording
        self.state = state
        toldAt = .now
        return true
    }

    func recording(_ seconds: TimeInterval) { say(State(step: .recording, seconds: seconds, clock: .now - seconds), until: .now + Self.patience) }

    /// It still records: said now and then, never for every second.
    func stillRecording(_ seconds: TimeInterval) {
        guard state?.step == .recording, -toldAt.timeIntervalSinceNow > Self.patience / 3 else { return }
        recording(seconds)
    }

    /// No date for these two: the app may be suspended meanwhile, and it is still true.
    func paused(_ seconds: TimeInterval) { say(State(step: .paused, seconds: seconds)) }
    func interrupted(_ seconds: TimeInterval, alerts: Bool) { say(State(step: .interrupted, seconds: seconds), alerts: alerts) }

    func saving() { say(State(step: .saving, seconds: state?.seconds ?? 0), until: .now + Self.patience) }

    func writing(_ note: RecordingAttributes.Note) { say(State(step: .writing, seconds: state?.seconds ?? 0, progress: 0, note: note), until: .now + Self.patience) }

    func wrote(_ progress: Double) {
        guard var state, state.step == .writing, progress - (state.progress ?? 0) >= 0.1 || -toldAt.timeIntervalSinceNow > Self.patience / 3 else { return }
        state.progress = progress
        say(state, until: .now + Self.patience)
    }

    /// It is in its space: said for a moment, and then the activity goes.
    func saved(hasText: Bool) {
        guard var state else { return }
        state.step = .saved
        state.hasText = hasText
        finish(state, after: Self.goodbye.lockScreen)
    }

    /// It is not in a space yet. This stays for longer: there is something to do.
    func kept() {
        guard let state else { return }
        finish(State(step: .kept, seconds: state.seconds), after: Self.reminder)
    }

    /// Without a word: the person threw it away in the app.
    func remove() {
        guard let recording else { return }
        forget()
        enqueue { await $0.end(recording, nil, after: 0) }
    }

    /// The app is being closed while it records. Nothing runs afterwards.
    func cut() {
        guard let recording, let state else { return }
        forget()
        activities.endNow(recording, State(step: .cut, seconds: state.seconds), after: Self.reminder)
    }

    /// Nothing records when the app has just started. What an app that was ended left behind goes at
    /// once, unless its sound is still to be saved: then it says so until it is.
    func reconcile(waiting: Set<String>) {
        for old in activities.shown where old != recording {
            if waiting.contains(old) {
                enqueue { await $0.update(old, State(step: .saving, seconds: 0), until: .now + Self.patience, alerts: false) }
            } else {
                enqueue { await $0.end(old, nil, after: 0) }
            }
        }
    }

    /// One that an app that was ended left behind is in its space now, or could not go into it.
    func recovered(_ old: String, _ note: RecordingAttributes.Note?) {
        guard old != recording, activities.shown.contains(old) else { return }
        let state = State(step: note == nil ? .kept : .saved, seconds: 0, note: note)
        enqueue { await $0.end(old, state, after: note == nil ? Self.reminder : Self.goodbye.lockScreen) }
    }

    private func say(_ state: State, until: Date? = nil, alerts: Bool = false) {
        guard let recording else { return }
        self.state = state
        toldAt = .now
        enqueue { await $0.update(recording, state, until: until, alerts: alerts) }
    }

    private func finish(_ state: State, after: TimeInterval) {
        guard let recording else { return }
        forget()
        enqueue { await $0.update(recording, state, until: nil, alerts: false) }
        // Beside the others: a new recording may start meanwhile.
        goodbye = Task { [last, goodbye, pause, activities] in
            await last?.value
            await goodbye?.value
            try? await Task.sleep(for: pause)
            await activities.end(recording, state, after: after)
        }
    }

    private func forget() {
        recording = nil
        state = nil
    }

    private func enqueue(_ work: @escaping @MainActor (any RecordingActivities) async -> Void) {
        let before = last
        let activities = activities
        last = Task {
            await before?.value
            await work(activities)
        }
    }
}
