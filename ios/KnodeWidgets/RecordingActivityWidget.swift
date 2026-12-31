import ActivityKit
import AppIntents
import KnodeBrand
import SwiftUI
import WidgetKit

/// A recording on the Lock Screen, in StandBy and in the Dynamic Island.
struct RecordingActivityWidget: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: RecordingAttributes.self) { context in
            LockScreenRecording(attributes: context.attributes, state: context.shown)
                .activitySystemActionForegroundColor(Color.kText)
                .widgetURL(context.shown.link)
        } dynamicIsland: { context in
            let state = context.shown
            return DynamicIsland {
                // With the camera between them, there is no room for the title beside the clock. All of
                // it goes in 160 points.
                DynamicIslandExpandedRegion(.leading) {
                    StepMark(step: state.step, size: 32).accessibilityHidden(true).padding(.leading, 6)
                }
                DynamicIslandExpandedRegion(.trailing) {
                    if state.hasClock { Clock(state: state).font(KFont.text(.title3, .semibold)).frame(height: 32).padding(.trailing, 6) }
                }
                DynamicIslandExpandedRegion(.bottom) {
                    VStack(alignment: .leading, spacing: 10) {
                        VStack(alignment: .leading, spacing: 1) {
                            Text(state.step.name).font(KFont.text(.subheadline, .semibold)).foregroundStyle(Color.kText).lineLimit(1).minimumScaleFactor(0.8)
                            TitleLine(attributes: context.attributes, state: state)
                        }
                        .padding(.horizontal, 6)
                        Actions(state: state, height: 38)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .dynamicTypeSize(...DynamicTypeSize.large)
                }
            } compactLeading: {
                StepMark(step: state.step, size: 22).padding(.leading, 2)
            } compactTrailing: {
                CompactTrailing(state: state)
            } minimal: {
                StepMark(step: state.step, size: 22)
            }
            .keylineTint(state.step == .recording ? Color.kIslandRed : Color.kBrand)
            .widgetURL(state.link)
        }
    }
}

private extension ActivityViewContext<RecordingAttributes> {
    /// What the app said last. When it has said nothing for too long, it is not there any more, and
    /// the activity does not go on saying that it records.
    var shown: RecordingAttributes.ContentState {
        guard isStale else { return state }
        var state = state
        switch state.step {
        case .recording, .saving: state.step = .cut
        case .writing: state.step = .saved
        default: break
        }
        return state
    }
}

private extension Color {
    /// The red of a recording on the black of the Dynamic Island, where the one of the bar is too dark.
    static let kIslandRed = Color(red: 1, green: 0.32, blue: 0.29)
}

private extension RecordingAttributes.ContentState {
    /// To its note once there is one, and to the recording before.
    var link: URL { note.map(KnodeLink.note) ?? KnodeLink.recording }

    /// The time says nothing of a recording that is only waiting to be saved.
    var hasClock: Bool {
        switch step {
        case .recording, .paused, .interrupted, .writing: true
        case .saving: seconds > 0
        case .saved, .kept, .cut: false
        }
    }

    var detail: LocalizedStringResource? {
        switch step {
        case .saved: hasText ? "The text is ready" : "The text comes when you open Knode"
        case .kept: "The sound is safe on this device. Open Knode."
        case .cut: "Open Knode to save what was recorded"
        default: nil
        }
    }
}

private extension RecordingAttributes.ContentState.Step {
    var name: LocalizedStringResource {
        switch self {
        case .recording: "Recording"
        case .paused: "Paused"
        case .interrupted: "Paused by a call or another app"
        case .saving: "Saving"
        case .writing: "Turning it into text"
        case .saved: "Saved"
        case .kept: "Not in a space yet"
        case .cut: "Recording stopped"
        }
    }

    var symbol: String {
        switch self {
        case .recording: "mic.fill"
        case .paused: "pause.fill"
        case .interrupted: "mic.slash.fill"
        case .saving: "square.and.arrow.down.fill"
        case .writing: "text.alignleft"
        case .saved: "checkmark"
        case .kept, .cut: "exclamationmark"
        }
    }
}

/// The state as a shape and a colour. Never the colour alone: each one has its symbol and its name.
private struct StepMark: View {
    var step: RecordingAttributes.ContentState.Step
    var size: CGFloat

    var body: some View {
        Image(systemName: step.symbol)
            .font(.system(size: size * 0.48, weight: .bold))
            .foregroundStyle(ink)
            .frame(width: size, height: size)
            .background(fill, in: .circle)
            .contentTransition(.symbolEffect(.replace))
            .accessibilityLabel(Text(step.name))
    }

    private var fill: Color {
        switch step {
        case .recording: .kRecording
        case .paused, .interrupted, .kept, .cut: .kLine
        case .saving, .writing, .saved: .kBrand
        }
    }

    private var ink: Color {
        switch step {
        case .recording: .kOnRecording
        case .paused, .interrupted, .kept, .cut: .kText
        case .saving, .writing, .saved: .kOnBrand
        }
    }
}

/// The time recorded. The system moves it by itself while it records.
private struct Clock: View {
    var state: RecordingAttributes.ContentState

    var body: some View {
        Group {
            if state.step == .recording, let clock = state.clock {
                Text(timerInterval: clock...clock.addingTimeInterval(24 * 3600), countsDown: false)
            } else {
                Text(Duration.seconds(state.seconds), format: state.seconds < 3600 ? .time(pattern: .minuteSecond) : .time(pattern: .hourMinuteSecond))
            }
        }
        .monospacedDigit()
        .multilineTextAlignment(.trailing)
        .lineLimit(1)
        .minimumScaleFactor(0.6)
        .foregroundStyle(state.step == .recording ? Color.kText : Color.kMuted)
        .accessibilityLabel("Recorded")
        .accessibilityValue(Text(Duration.seconds(state.seconds), format: .units(allowed: [.hours, .minutes, .seconds], width: .wide)))
    }
}

private struct CompactTrailing: View {
    var state: RecordingAttributes.ContentState

    var body: some View {
        switch state.step {
        case .recording, .paused, .interrupted:
            // The text of a timer takes all the width it is offered.
            Clock(state: state).font(KFont.text(.subheadline, .semibold)).frame(width: state.seconds < 3600 ? 46 : 64)
        case .writing:
            ProgressView(value: state.progress ?? 0).progressViewStyle(.circular).tint(Color.kBrand).frame(width: 20, height: 20).frame(width: 46, alignment: .trailing)
                .accessibilityLabel("Turning it into text")
        default:
            Text(state.step.short).font(KFont.text(.footnote, .semibold)).foregroundStyle(Color.kText).lineLimit(1).frame(minWidth: 46, alignment: .trailing)
        }
    }
}

private extension RecordingAttributes.ContentState.Step {
    var short: LocalizedStringResource {
        switch self {
        case .saving: "Saving"
        case .saved: "Saved"
        default: "Open"
        }
    }
}

/// What kind of recording it is, by its symbol, and its title. The title goes when the person hides
/// what is private with the device locked.
private struct TitleLine: View {
    var attributes: RecordingAttributes
    var state: RecordingAttributes.ContentState

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 6) {
                Image(systemName: attributes.kind == .meeting ? "person.2.fill" : "waveform")
                    .font(.system(.footnote, weight: .semibold))
                    .accessibilityLabel(attributes.kind == .meeting ? Text("Meeting") : Text("Voice note"))
                Text(attributes.title).lineLimit(1).privacySensitive()
            }
            if let detail = state.detail { Text(detail).lineLimit(2).fixedSize(horizontal: false, vertical: true) }
        }
        .font(KFont.text(.subheadline, .medium))
        .foregroundStyle(Color.kMuted)
    }
}

/// Pause or go on, and stop and save. There is no way to throw a recording away from here.
private struct Actions: View {
    var state: RecordingAttributes.ContentState
    var height: CGFloat = 44

    var body: some View {
        switch state.step {
        case .recording:
            HStack(spacing: 10) {
                Button(intent: PauseRecordingIntent()) { Label("Pause", systemImage: "pause.fill") }.buttonStyle(PillStyle(fill: .kLine, ink: .kText, height: height))
                stop
            }
        case .paused, .interrupted:
            HStack(spacing: 10) {
                Button(intent: ResumeRecordingIntent()) { Label("Continue", systemImage: "mic.fill") }.buttonStyle(PillStyle(fill: .kBrand, ink: .kOnBrand, height: height))
                stop
            }
        case .writing:
            ProgressView(value: state.progress ?? 0).tint(Color.kBrand).accessibilityLabel("Turning it into text")
                .padding(.horizontal, height < 44 ? 6 : 0).padding(.bottom, height < 44 ? 10 : 0)
        case .saving, .saved, .kept, .cut: EmptyView()
        }
    }

    private var stop: some View {
        Button(intent: StopRecordingIntent()) { Label("Stop and save", systemImage: "stop.fill") }
            .buttonStyle(PillStyle(fill: .kRecording, ink: .kOnRecording, height: height))
    }
}

private struct PillStyle: ButtonStyle {
    var fill: Color
    var ink: Color
    var height: CGFloat

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(KFont.text(.subheadline, .semibold))
            .lineLimit(1)
            .minimumScaleFactor(0.7)
            .foregroundStyle(ink)
            .padding(.horizontal, 10)
            .frame(maxWidth: .infinity, minHeight: height)
            .background(fill, in: .capsule)
            .contentShape(.capsule)
            .opacity(configuration.isPressed ? 0.7 : 1)
    }
}

private struct LockScreenRecording: View {
    var attributes: RecordingAttributes
    var state: RecordingAttributes.ContentState

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 12) {
                StepMark(step: state.step, size: 40).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(state.step.name).font(KFont.text(.headline, .semibold)).foregroundStyle(Color.kText).lineLimit(2).minimumScaleFactor(0.8)
                    TitleLine(attributes: attributes, state: state)
                }
                Spacer(minLength: 0)
                if !state.hasClock {
                    KnodeGridShape(rows: KnodeIcon.knode.rows).fill(Color.kBrand, style: FillStyle(eoFill: true)).frame(width: 21, height: 21)
                        .accessibilityLabel("Knode")
                } else {
                    Clock(state: state).font(KFont.text(.title, .semibold)).frame(width: state.seconds < 600 ? 66 : state.seconds < 3600 ? 86 : 116, alignment: .trailing)
                        .layoutPriority(1)
                }
            }
            Actions(state: state)
        }
        .padding(16)
        .frame(maxWidth: .infinity)
        // Not `activityBackgroundTint`: the Lock Screen may take that one for light under a text for dark.
        .background(Color.kBackground)
        // Taller than 160 points, the system cuts it.
        .dynamicTypeSize(...DynamicTypeSize.xxLarge)
    }
}
