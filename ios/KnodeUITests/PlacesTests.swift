import XCTest

/// Projects, and coming back to the app: where a note is, where the person was, and what the icon
/// offers. `TEST_RUNNER_KNODE_PICTURES=<folder>` keeps a picture of each step.
final class PlacesTests: XCTestCase {
    @MainActor private var springboard: XCUIApplication { XCUIApplication(bundleIdentifier: "com.apple.springboard") }

    override func setUp() { continueAfterFailure = false }

    @MainActor private func launch(_ arguments: String...) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages", "(en)", "-AppleLocale", "en_GB", "-knode-welcomed"] + arguments
        app.launch()
        return app
    }

    @MainActor private func shoot(_ name: String) {
        guard let folder = ProcessInfo.processInfo.environment["KNODE_PICTURES"] else { return }
        Thread.sleep(forTimeInterval: 0.7)
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(filePath: folder).appending(path: "\(name).png"))
    }

    @MainActor private func row(_ title: String, in app: XCUIApplication) -> XCUIElement {
        app.buttons.containing(NSPredicate(format: "label BEGINSWITH %@", title)).firstMatch
    }

    @MainActor private func openSidebar(_ app: XCUIApplication) {
        if UIDevice.current.userInterfaceIdiom == .phone { app.navigationBars.buttons.element(boundBy: 0).tap() }
        XCTAssertTrue(app.staticTexts["All Notes"].firstMatch.waitForExistence(timeout: 5))
    }

    @MainActor func testANoteMovesToAProjectAndBack() {
        let app = launch("-knode-test-library", UUID().uuidString, "-knode-demo")
        let note = row("Bernoulli numbers", in: app)
        XCTAssertTrue(note.waitForExistence(timeout: 10))
        note.press(forDuration: 1)
        XCTAssertTrue(app.buttons["Move to Project…"].waitForExistence(timeout: 5))
        shoot("10-list-menu")
        app.buttons["Move to Project…"].tap()
        XCTAssertTrue(app.buttons["No project"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["No project"].isSelected)
        shoot("10-choose")
        app.buttons["Analytical Engine"].firstMatch.tap()
        XCTAssertTrue(app.buttons["toast-undo"].waitForExistence(timeout: 5))
        shoot("10-moved")
        app.buttons["toast-undo"].tap()

        note.tap()
        XCTAssertTrue(app.buttons["note-menu"].firstMatch.waitForExistence(timeout: 5))
        app.buttons["note-menu"].firstMatch.tap()
        XCTAssertTrue(app.buttons["Move to Project…"].waitForExistence(timeout: 5))
        shoot("10-note-menu")
        app.buttons["Move to Project…"].tap()
        XCTAssertTrue(app.buttons["No project"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["No project"].isSelected)
    }

    @MainActor func testAProjectIsRenamedDeletedAndTakenBack() {
        let app = launch("-knode-test-library", UUID().uuidString, "-knode-demo")
        XCTAssertTrue(row("Note G", in: app).waitForExistence(timeout: 10))
        openSidebar(app)
        let project = row("Analytical Engine", in: app)
        XCTAssertTrue(project.waitForExistence(timeout: 5))
        // The one that is open too: renaming it does not leave the sidebar.
        project.tap()
        XCTAssertTrue(row("Decision", in: app).waitForExistence(timeout: 5))
        openSidebar(app)
        project.press(forDuration: 1)
        XCTAssertTrue(app.buttons["Rename"].waitForExistence(timeout: 5))
        shoot("11-menu")
        app.buttons["Rename"].tap()
        let field = app.alerts.textFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        shoot("11-rename")
        field.typeText(" Two")
        app.alerts.buttons["Rename"].tap()
        let renamed = row("Analytical Engine Two", in: app)
        XCTAssertTrue(renamed.waitForExistence(timeout: 5))
        renamed.press(forDuration: 1)
        app.buttons["Delete"].firstMatch.tap()
        XCTAssertTrue(app.buttons["Delete Project"].firstMatch.waitForExistence(timeout: 5))
        shoot("11-delete")
        app.buttons["Delete Project"].firstMatch.tap()
        XCTAssertTrue(app.buttons["toast-undo"].waitForExistence(timeout: 5))
        XCTAssertTrue(renamed.waitForNonExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["All Notes"].firstMatch.exists)
        shoot("11-deleted")
        app.buttons["toast-undo"].tap()
        XCTAssertTrue(renamed.waitForExistence(timeout: 5))
    }

    @MainActor func testANewStartOpensWhereThePersonWas() {
        let library = UUID().uuidString
        var app = launch("-knode-test-library", library, "-knode-demo")
        XCTAssertTrue(row("Note G", in: app).waitForExistence(timeout: 10))
        openSidebar(app)
        row("Analytical Engine", in: app).tap()
        let note = row("Decision", in: app)
        XCTAssertTrue(note.waitForExistence(timeout: 5))
        note.tap()
        XCTAssertTrue(app.buttons["note-menu"].firstMatch.waitForExistence(timeout: 5))
        XCUIDevice.shared.press(.home)
        Thread.sleep(forTimeInterval: 2)
        app.terminate()

        app = launch("-knode-test-library", library, "-knode-keep")
        XCTAssertTrue(app.staticTexts["Decision: store numbers as decimals"].firstMatch.waitForExistence(timeout: 10))
        XCTAssertTrue(app.buttons["note-menu"].firstMatch.exists)
        shoot("21-note-again")
        guard UIDevice.current.userInterfaceIdiom == .phone else { return }
        app.navigationBars.buttons.element(boundBy: 0).tap()
        XCTAssertTrue(app.navigationBars["Analytical Engine"].waitForExistence(timeout: 5))
        XCTAssertTrue(note.waitForExistence(timeout: 5))
        shoot("21-section-again")
    }

    @MainActor func testASearchThatFindsNothingStartsItsNote() {
        let app = launch("-knode-test-library", UUID().uuidString, "-knode-demo")
        let search = app.searchFields.firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 10))
        search.tap()
        search.typeText("Quince jam")
        let create = app.buttons["Create note “Quince jam”"]
        XCTAssertTrue(create.waitForExistence(timeout: 5))
        shoot("24-nothing-found")
        create.tap()
        XCTAssertTrue(app.buttons["done"].waitForExistence(timeout: 5))
        shoot("24-new-note")
        app.buttons["done"].tap()
        if UIDevice.current.userInterfaceIdiom == .phone { app.navigationBars.buttons.element(boundBy: 0).tap() }
        XCTAssertTrue(row("Quince jam", in: app).waitForExistence(timeout: 5))
    }

    /// With the app open behind, and with it closed, which opens the notes of the simulator and writes
    /// none. XCTest waits minutes for the menu of the icon to be still, so it runs only when asked.
    @MainActor func testTheQuickActionsOfTheIcon() throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["KNODE_PICTURES"] != nil)
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages", "(en)"]
        app.launch()
        if app.buttons["continue"].waitForExistence(timeout: 5) {
            for step in ["continue", "new-space", "start"] {
                _ = app.buttons[step].waitForExistence(timeout: 5)
                app.buttons[step].tap()
            }
        }
        app.terminate()
        choose("Record a Voice Note", picture: "23-icon")
        XCTAssertTrue(app.buttons["I Understand"].waitForExistence(timeout: 10))
        shoot("23-voice-note-asks-first")

        app.launchArguments += ["-knode-welcomed", "-knode-test-library", UUID().uuidString, "-knode-demo", "-knode-open", "Note G"]
        app.launch()
        XCTAssertTrue(app.buttons["note-menu"].firstMatch.waitForExistence(timeout: 10))
        choose("Search")
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 10))
        XCTAssertTrue(app.searchFields.firstMatch.exists)
        shoot("23-search")
    }

    @MainActor private func choose(_ action: String, picture: String? = nil) {
        XCUIDevice.shared.press(.home)
        let icon = springboard.icons["Knode"].firstMatch
        XCTAssertTrue(icon.waitForExistence(timeout: 5))
        Thread.sleep(forTimeInterval: 1)
        if !icon.isHittable { springboard.swipeLeft(); Thread.sleep(forTimeInterval: 1) }
        icon.press(forDuration: 1.2)
        // iOS writes them in the language of the simulator.
        let titles = ["Search": "Buscar", "New Note": "Nueva nota", "Record a Voice Note": "Grabar una nota de voz"]
        let button = springboard.buttons.matching(NSPredicate(format: "label IN %@", [action, titles[action]!])).firstMatch
        XCTAssertTrue(button.waitForExistence(timeout: 5))
        if let picture { shoot(picture) }
        button.tap()
    }
}
