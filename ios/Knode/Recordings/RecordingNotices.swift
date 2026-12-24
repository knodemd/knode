import UserNotifications

/// Tells the person, outside the app, that a recording is not going on.
struct RecordingNotices: Sendable {
    private static let id = "recording-paused"

    /// Asked for once, when the first recording has started, which is when it makes sense.
    func ask() {
        Task { _ = try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) }
    }

    func paused() {
        let content = UNMutableNotificationContent()
        content.title = String(localized: "Recording paused")
        content.body = String(localized: "Another app took the microphone. What you recorded is safe. Open Knode to go on.")
        content.sound = .default
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: Self.id, content: content, trigger: nil))
    }

    func resumed() { UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: [Self.id]) }
}
