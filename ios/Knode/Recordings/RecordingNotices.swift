import UserNotifications

/// Tells the person, with the app away, what they would want to know of a recording.
@MainActor
protocol RecordingTelling {
    /// Asks whether it may, once.
    func ask()
    func paused(_ title: String)
    /// It goes on, or the app is in front: the notice of the pause has nothing to say any more.
    func forgetPause()
    /// It ended without the person stopping it.
    func stopped(_ title: String)
    /// It is not in a space.
    func kept(_ title: String)
    func text(of title: String, in note: RecordingAttributes.Note, isReady: Bool)
}

struct RecordingNotices: RecordingTelling {
    private static let id = "recording-paused"
    nonisolated private static let link = "link"
    private static let category = "recording"

    /// Before the app finishes launching. `open` gets the link of the note of a notice.
    static func listen(_ open: @escaping @MainActor (URL) -> Void) -> Listener {
        let center = UNUserNotificationCenter.current()
        // What shows instead of the text to someone who hides the previews.
        center.setNotificationCategories([UNNotificationCategory(
            identifier: category, actions: [], intentIdentifiers: [],
            hiddenPreviewsBodyPlaceholder: String(localized: "About a recording"), options: []
        )])
        let listener = Listener(open: open)
        center.delegate = listener
        return listener
    }

    final class Listener: NSObject, UNUserNotificationCenterDelegate {
        private let open: @MainActor (URL) -> Void
        init(open: @escaping @MainActor (URL) -> Void) { self.open = open }

        // With the app in front its screens say it.
        func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification) async -> UNNotificationPresentationOptions { [] }

        func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
            guard let text = response.notification.request.content.userInfo[RecordingNotices.link] as? String, let url = URL(string: text) else { return }
            await open(url)
        }
    }

    func ask() {
        Task { _ = try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) }
    }

    func paused(_ title: String) {
        send(Self.id, title, String(localized: "Paused: a call or another app has the microphone. What you recorded is safe."), KnodeLink.recording)
    }

    func forgetPause() { UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: [Self.id]) }

    func stopped(_ title: String) {
        forgetPause()
        send("recording-stopped", title, String(localized: "The recording stopped by itself. What was recorded until then is saved."), KnodeLink.recording)
    }

    func kept(_ title: String) {
        send("recording-kept", title, String(localized: "It could not be saved into the space. The sound is safe on this device: open Knode."), KnodeLink.recording)
    }

    func text(of title: String, in note: RecordingAttributes.Note, isReady: Bool) {
        let body = isReady ? String(localized: "The text of your recording is ready.") : String(localized: "Knode couldn't turn this recording into text. The sound is in its note.")
        send("recording-text-\(note.id)", title, body, KnodeLink.note(note))
    }

    private func send(_ id: String, _ title: String, _ body: String, _ link: URL) {
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = body
        content.sound = .default
        content.categoryIdentifier = Self.category
        content.userInfo = [Self.link: link.absoluteString]
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: id, content: content, trigger: nil))
    }
}
