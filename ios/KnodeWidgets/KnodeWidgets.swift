import AppIntents
import SwiftUI
import WidgetKit

@main
struct KnodeWidgets: WidgetBundle {
    var body: some Widget {
        RecordingActivityWidget()
        VoiceNoteControl()
    }
}

/// In Control Center, on the Lock Screen and on the Action button.
struct VoiceNoteControl: ControlWidget {
    var body: some ControlWidgetConfiguration {
        StaticControlConfiguration(kind: "md.knode.record") {
            ControlWidgetButton(action: StartVoiceNoteIntent()) { Label("Voice note in Knode", systemImage: "mic.fill") }
        }
        .displayName("Voice note")
        .description("Starts recording a voice note in Knode.")
    }
}
