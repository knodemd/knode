import UIKit
import XCTest

/// Connecting to the Mac as a person does it.
final class ConnectTests: XCTestCase {
    /// `http://127.0.0.1:1`, where nothing answers, an account and a secret of nobody.
    private static let nobody = "knode://pair#v1.aHR0cDovLzEyNy4wLjAuMTox.\(String(repeating: "a", count: 26)).\(String(repeating: "d3d3", count: 10))d3c"

    @MainActor private func launch(_ arguments: String...) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages", "(en)", "-AppleLocale", "en_GB", "-knode-test-library", UUID().uuidString] + arguments
        app.launch()
        return app
    }

    override func setUp() { continueAfterFailure = false }

    /// The simulator has no camera: it says so, and the code is pasted. A Mac that does not answer
    /// is said too, and nothing here changes.
    @MainActor func testPastingACodeOfAMacThatDoesNotAnswer() {
        UIPasteboard.general.string = Self.nobody
        let app = launch("-knode-welcomed", "-knode-sheet", "devices")
        XCTAssertTrue(app.buttons["connect"].firstMatch.waitForExistence(timeout: 10))
        app.buttons["connect"].firstMatch.tap()
        XCTAssertTrue(app.staticTexts["Connect to your Mac"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["There is no camera to use here"].exists)
        app.buttons["Paste"].firstMatch.tap()
        XCTAssertTrue(app.staticTexts["127.0.0.1:1"].waitForExistence(timeout: 5))
        app.buttons["connect-continue"].tap()
        XCTAssertTrue(app.staticTexts["Your Mac doesn't answer"].waitForExistence(timeout: 30))
        app.buttons["Scan another code"].tap()
        XCTAssertTrue(app.staticTexts["Connect to your Mac"].waitForExistence(timeout: 5))
        app.buttons["Close"].firstMatch.tap()
        XCTAssertTrue(app.buttons["connect"].waitForExistence(timeout: 5))
    }

    /// A link of the Camera only asks, over whatever is open, and in the first run too.
    @MainActor func testALinkAsksBeforeAnything() throws {
        let link = try XCTUnwrap(URL(string: Self.nobody))
        let app = launch("-knode-welcomed", "-knode-sheet", "settings")
        XCTAssertTrue(app.buttons["devices"].waitForExistence(timeout: 5))
        XCUIDevice.shared.system.open(link)
        allow()
        XCTAssertTrue(app.staticTexts["Connect to this computer?"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts["127.0.0.1:1"].exists)
        app.buttons["cancel-connect"].tap()
        XCTAssertTrue(app.staticTexts["Connect to your Mac"].waitForExistence(timeout: 5))
        app.terminate()

        let new = launch()
        XCTAssertTrue(new.buttons["continue"].waitForExistence(timeout: 10))
        XCUIDevice.shared.system.open(link)
        allow()
        XCTAssertTrue(new.staticTexts["Connect to this computer?"].waitForExistence(timeout: 10))
    }

    /// iOS may ask before it opens the app.
    @MainActor private func allow() {
        let open = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Open"]
        if open.waitForExistence(timeout: 2) { open.tap() }
    }

    /// From the first run to a note of the Mac, with a real one. `scripts/test-devices.sh` runs it:
    /// it gives the code, compares the number this leaves and says yes.
    @MainActor func testARealMacFromTheFirstRun() throws {
        let environment = ProcessInfo.processInfo.environment
        guard let code = environment["KNODE_DEVICE_CODE"], let folder = environment["KNODE_DEVICE_FOLDER"].map({ URL(filePath: $0, directoryHint: .isDirectory) }) else {
            throw XCTSkip("Run scripts/test-devices.sh")
        }
        UIPasteboard.general.string = code
        let app = launch()
        app.buttons["continue"].tap()
        app.buttons["bring-space"].firstMatch.tap()
        app.buttons["Paste"].firstMatch.tap()
        app.buttons["connect-continue"].tap()
        let number = app.staticTexts["connect-number"]
        if !number.waitForExistence(timeout: 30) { try shot(app, "no-number", in: folder) }
        XCTAssertTrue(number.exists)
        try shot(app, "compare", in: folder)
        // Away and back, as when the person looks at something else.
        XCUIDevice.shared.press(.home)
        Thread.sleep(forTimeInterval: 3)
        app.activate()
        XCTAssertTrue(number.waitForExistence(timeout: 5))
        try number.label.filter(\.isNumber).write(to: folder.appending(path: "number"), atomically: true, encoding: .utf8)

        XCTAssertTrue(app.buttons["connect-yes"].waitForExistence(timeout: 60))
        try shot(app, "who", in: folder)
        app.buttons["connect-yes"].tap()
        let go = app.buttons["go-to-notes"]
        XCTAssertTrue(go.waitForExistence(timeout: 60))
        XCTAssertTrue(app.staticTexts["On this device"].waitForExistence(timeout: 60) || app.staticTexts.containing(NSPredicate(format: "label CONTAINS 'On this device'")).firstMatch.exists)
        try shot(app, "joined", in: folder)
        go.tap()
        XCTAssertTrue(app.staticTexts["From the Mac"].firstMatch.waitForExistence(timeout: 30))

        app.buttons["new-note"].firstMatch.tap()
        let title = app.textViews["title"].exists ? app.textViews["title"] : app.textFields["title"]
        XCTAssertTrue(title.waitForExistence(timeout: 5))
        title.typeText("From the phone\n")
        app.buttons["done"].tap()
        // The script sees it on the Mac.
        let seen = folder.appending(path: "seen").path
        let end = Date(timeIntervalSinceNow: 90)
        while !FileManager.default.fileExists(atPath: seen), Date() < end { Thread.sleep(forTimeInterval: 0.5) }
        XCTAssertTrue(FileManager.default.fileExists(atPath: seen))

        for _ in 0..<2 where !app.buttons["spaces"].waitForExistence(timeout: 2) { app.navigationBars.buttons.element(boundBy: 0).tap() }
        app.buttons["spaces"].firstMatch.tap()
        app.buttons["Devices"].firstMatch.tap()
        XCTAssertTrue(app.staticTexts.containing(NSPredicate(format: "label CONTAINS 'This device'")).firstMatch.waitForExistence(timeout: 10))
        try shot(app, "devices", in: folder)
    }

    @MainActor private func shot(_ app: XCUIApplication, _ name: String, in folder: URL) throws {
        try app.screenshot().pngRepresentation.write(to: folder.appending(path: "e2e-\(name).png"))
    }
}
