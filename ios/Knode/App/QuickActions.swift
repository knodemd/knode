import UIKit

/// What a long press on the icon offers. The list itself is in the Info.plist (`project.yml`), so it is
/// there before the first launch.
enum QuickAction: String {
    case newNote = "new-note"
    case search
    case voiceNote = "voice-note"
}

/// Only to hear of the quick actions, which SwiftUI does not tell of.
final class AppDelegate: NSObject, UIApplicationDelegate {
    func application(_ application: UIApplication, configurationForConnecting session: UISceneSession, options: UIScene.ConnectionOptions) -> UISceneConfiguration {
        // The one that started the app.
        if let item = options.shortcutItem, let action = QuickAction(rawValue: item.type) { Launch.shared.run(action) }
        let configuration = UISceneConfiguration(name: nil, sessionRole: session.role)
        configuration.delegateClass = SceneDelegate.self
        return configuration
    }
}

final class SceneDelegate: NSObject, UIWindowSceneDelegate {
    func windowScene(_ windowScene: UIWindowScene, performActionFor item: UIApplicationShortcutItem) async -> Bool {
        guard let action = QuickAction(rawValue: item.type) else { return false }
        Launch.shared.run(action)
        return true
    }
}
