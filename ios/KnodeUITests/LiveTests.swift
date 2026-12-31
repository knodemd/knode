import XCTest

/// A recording outside the app, over the Lock Screen and the Dynamic Island of the simulator. It
/// depends on how the system draws them, so it runs only with `TEST_RUNNER_KNODE_LIVE`, the folder
/// for its pictures.
final class LiveTests: XCTestCase {
    @MainActor private var springboard: XCUIApplication { XCUIApplication(bundleIdentifier: "com.apple.springboard") }

    override func setUp() { continueAfterFailure = true }

    @MainActor private func folder() throws -> URL {
        guard let path = ProcessInfo.processInfo.environment["KNODE_LIVE"] else { throw XCTSkip("Only when asked") }
        return URL(filePath: path)
    }

    @MainActor private func launch(_ arguments: [String]) -> XCUIApplication {
        let app = XCUIApplication()
        let language = ProcessInfo.processInfo.environment["KNODE_LIVE_LANGUAGE"] ?? "en"
        app.launchArguments = ["-AppleLanguages", "(\(language))", "-knode-test-library", UUID().uuidString, "-knode-welcomed"] + arguments
        app.launch()
        return app
    }

    @MainActor private func shoot(_ name: String, _ folder: URL) throws {
        try XCUIScreen.main.screenshot().pngRepresentation.write(to: folder.appending(path: "\(name).png"))
    }

    /// Both, or the one the simulator is in.
    @MainActor private var appearances: [(String, XCUIDevice.Appearance)] {
        let both: [(String, XCUIDevice.Appearance)] = [("light", .light), ("dark", .dark)]
        guard let only = ProcessInfo.processInfo.environment["KNODE_LIVE_APPEARANCE"] else { return both }
        return both.filter { $0.0 == only }
    }

    /// Locks it, or wakes it up on the Lock Screen.
    @MainActor private func pressLock() {
        XCUIDevice.shared.perform(NSSelectorFromString("pressLockButton"))
        Thread.sleep(forTimeInterval: 1.5)
    }

    @MainActor private func openIsland() {
        springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.035)).press(forDuration: 1.2)
        Thread.sleep(forTimeInterval: 1)
    }

    /// The first time iOS asks on the Lock Screen whether the app may show them.
    @MainActor private func allowActivities() {
        for _ in 0..<2 { askForActivities() }
    }

    @MainActor private func askForActivities() {
        let app = launch(["-knode-live", "paused"])
        Thread.sleep(forTimeInterval: 3)
        pressLock()
        pressLock()
        for answer in ["Allow", "Always Allow"] {
            let allow = springboard.buttons[answer]
            if allow.waitForExistence(timeout: 2) { allow.tap(); Thread.sleep(forTimeInterval: 1) }
        }
        XCUIDevice.shared.press(.home)
        app.terminate()
    }

    /// Every state, in light and dark.
    @MainActor func testShots() throws {
        let folder = try folder()
        let steps = (ProcessInfo.processInfo.environment["KNODE_LIVE_STEPS"] ?? "recording,paused,interrupted,saving,writing,saved,kept,cut").split(separator: ",")
        allowActivities()
        for (name, appearance) in appearances {
            XCUIDevice.shared.appearance = appearance
            for step in steps {
                let app = launch(["-knode-live", String(step), "-knode-live-kind", step == "paused" ? "meeting" : "note"])
                Thread.sleep(forTimeInterval: 2.5)
                XCUIDevice.shared.press(.home)
                Thread.sleep(forTimeInterval: 1.5)
                try shoot("\(step)-\(name)-island", folder)
                if ProcessInfo.processInfo.environment["KNODE_LIVE_NO_ISLAND"] == nil {
                    openIsland()
                    try shoot("\(step)-\(name)-expanded", folder)
                    XCUIDevice.shared.press(.home)
                }
                pressLock()
                pressLock()
                try shoot("\(step)-\(name)-lock", folder)
                XCUIDevice.shared.press(.home)
                Thread.sleep(forTimeInterval: 1)
                app.terminate()
            }
        }
    }

    /// Over another app where there is no Dynamic Island, the banner follows light and dark.
    @MainActor func testBanner() throws {
        let folder = try folder()
        allowActivities()
        for (name, appearance) in appearances {
            XCUIDevice.shared.appearance = appearance
            let app = launch(["-knode-live", "interrupted", "-knode-live-alert"])
            Thread.sleep(forTimeInterval: 1)
            XCUIDevice.shared.press(.home)
            for shot in 1...6 {
                try shoot("banner-\(name)-\(shot)", folder)
                Thread.sleep(forTimeInterval: 0.7)
            }
            app.terminate()
        }
    }

    /// Pause, go on, and stop and save, without opening the app.
    @MainActor func testTheButtonsOfTheLockScreen() throws {
        let folder = try folder()
        allowActivities()
        let app = launch([])
        app.buttons["record"].firstMatch.tap()
        app.buttons["I Understand"].tap()
        app.buttons["start-recording"].tap()
        XCTAssertTrue(app.buttons["stop-recording"].waitForExistence(timeout: 10))
        try shoot("flow-1-app", folder)
        pressLock()
        Thread.sleep(forTimeInterval: 3)
        pressLock()
        try shoot("flow-2-recording", folder)
        let pause = springboard.buttons["Pause"].firstMatch
        XCTAssertTrue(pause.waitForExistence(timeout: 5))
        pause.tap()
        let goOn = springboard.buttons["Continue"].firstMatch
        XCTAssertTrue(goOn.waitForExistence(timeout: 5))
        try shoot("flow-3-paused", folder)
        // Long enough for iOS to suspend the app.
        Thread.sleep(forTimeInterval: 12)
        goOn.tap()
        XCTAssertTrue(pause.waitForExistence(timeout: 5))
        try shoot("flow-4-again", folder)
        Thread.sleep(forTimeInterval: 2)
        springboard.buttons["Stop and save"].firstMatch.tap()
        XCTAssertTrue(pause.waitForNonExistence(timeout: 5))
        try shoot("flow-5-stopped", folder)
        Thread.sleep(forTimeInterval: 45)
        try shoot("flow-6-gone", folder)
        app.activate()
        XCTAssertTrue(app.buttons.containing(NSPredicate(format: "label CONTAINS 'Voice note'")).firstMatch.waitForExistence(timeout: 10))
        try shoot("flow-7-saved", folder)
    }

    /// An app that is ended while it records leaves nothing behind.
    @MainActor func testAnEndedAppLeavesNothing() throws {
        let folder = try folder()
        let app = launch([])
        app.buttons["record"].firstMatch.tap()
        app.buttons["I Understand"].tap()
        app.buttons["start-recording"].tap()
        XCTAssertTrue(app.buttons["stop-recording"].waitForExistence(timeout: 10))
        Thread.sleep(forTimeInterval: 3)
        app.terminate()
        _ = launch([])
        Thread.sleep(forTimeInterval: 12)
        pressLock()
        pressLock()
        try shoot("ended-lock", folder)
        XCTAssertFalse(springboard.buttons["Pause"].exists)
        XCTAssertFalse(springboard.buttons["Stop and save"].exists)
    }
}
