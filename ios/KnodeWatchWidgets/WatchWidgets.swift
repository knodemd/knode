import SwiftUI
import WidgetKit

@main
struct KnodeWatchWidgets: WidgetBundle {
    var body: some Widget {
        OpenKnodeWidget()
        RecordControl()
    }
}

/// On the watch face. A touch opens Knode, one more records: faces are touched by accident.
struct OpenKnodeWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "md.knode.watch.open", provider: Provider()) { _ in
            OpenKnodeView().containerBackground(.clear, for: .widget)
        }
        .configurationDisplayName("Record")
        .description("Opens Knode to record a voice note or a conversation.")
        .supportedFamilies([.accessoryCircular, .accessoryCorner, .accessoryInline, .accessoryRectangular])
    }

    struct Entry: TimelineEntry { var date: Date }

    /// It always shows the same.
    struct Provider: TimelineProvider {
        func placeholder(in context: Context) -> Entry { Entry(date: .now) }
        func getSnapshot(in context: Context, completion: @escaping (Entry) -> Void) { completion(Entry(date: .now)) }
        func getTimeline(in context: Context, completion: @escaping (Timeline<Entry>) -> Void) {
            completion(Timeline(entries: [Entry(date: .now)], policy: .never))
        }
    }
}

private struct OpenKnodeView: View {
    @Environment(\.widgetFamily) private var family

    var body: some View {
        switch family {
        case .accessoryInline: Label("Record in Knode", systemImage: "mic.fill")
        case .accessoryRectangular:
            Label { Text("Record in Knode").font(.headline) } icon: { Image(systemName: "mic.fill") }.widgetAccentable()
        case .accessoryCorner: Image(systemName: "mic.fill").font(.title2).widgetAccentable().widgetLabel("Knode")
        default:
            ZStack {
                AccessoryWidgetBackground()
                Image(systemName: "mic.fill").font(.title2).widgetAccentable()
            }
            .accessibilityLabel("Record in Knode")
        }
    }
}

/// In Control Center. A control is not touched by accident: it records at once.
struct RecordControl: ControlWidget {
    var body: some ControlWidgetConfiguration {
        StaticControlConfiguration(kind: "md.knode.watch.record") {
            ControlWidgetButton(action: RecordIntent()) { Label("Record in Knode", systemImage: "mic.fill") }
        }
        .displayName("Record")
        .description("Starts a voice note in Knode.")
    }
}
