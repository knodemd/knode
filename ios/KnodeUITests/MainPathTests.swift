import XCTest

/// The path everyone takes: write a note, find it, change it, delete it and take that back.
final class MainPathTests: XCTestCase {
    @MainActor private func launch(_ arguments: String...) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages", "(en)", "-AppleLocale", "en_GB", "-knode-test-library", UUID().uuidString] + arguments
        app.launch()
        return app
    }

    override func setUp() { continueAfterFailure = false }

    @MainActor func testWriteFindChangeDeleteAndTakeBack() {
        let app = launch("-knode-welcomed")
        app.buttons["new-note"].firstMatch.tap()

        let title = app.textViews["title"].exists ? app.textViews["title"] : app.textFields["title"]
        XCTAssertTrue(title.waitForExistence(timeout: 5))
        title.typeText("Loom\n")
        let body = app.textViews["body"]
        XCTAssertTrue(body.waitForExistence(timeout: 5))
        body.typeText("It weaves flowers")
        app.buttons["done"].tap()
        XCTAssertTrue(app.staticTexts["It weaves flowers"].waitForExistence(timeout: 5))

        app.buttons["edit"].tap()
        XCTAssertTrue(body.waitForExistence(timeout: 5))
        body.tap()
        body.typeText(" and leaves")
        app.buttons["done"].tap()
        XCTAssertTrue(app.staticTexts.containing(NSPredicate(format: "label CONTAINS 'leaves'")).firstMatch.waitForExistence(timeout: 5))
        goBack(app)

        let search = app.searchFields.firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 5))
        search.tap()
        search.typeText("leav")
        let row = app.buttons.containing(NSPredicate(format: "label CONTAINS 'Loom'")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        row.tap()

        app.buttons["note-menu"].firstMatch.tap()
        // On an iPad the note is already there, and a tap may meet the bar while it is changed for
        // the one of the note just chosen.
        if !app.buttons["Delete"].firstMatch.waitForExistence(timeout: 2) { app.buttons["note-menu"].firstMatch.tap() }
        app.buttons["Delete"].firstMatch.tap()
        let undo = app.buttons["toast-undo"]
        XCTAssertTrue(undo.waitForExistence(timeout: 5))
        XCTAssertTrue(row.waitForNonExistence(timeout: 5))
        undo.tap()
        XCTAssertTrue(row.waitForExistence(timeout: 5))
    }

    /// Reading and writing are one tap apart, and links still open their note.
    @MainActor func testATapOnTheTextStartsWritingThere() {
        let app = launch("-knode-welcomed", "-knode-demo", "-knode-open", "Note G")
        let link = app.links["Bernoulli"].firstMatch
        XCTAssertTrue(link.waitForExistence(timeout: 10))
        link.tap()
        XCTAssertTrue(app.staticTexts["Bernoulli numbers"].firstMatch.waitForExistence(timeout: 5))
        XCTAssertFalse(app.textViews["body"].exists)
        app.navigationBars.buttons["Back"].firstMatch.tap()

        app.staticTexts["The table"].firstMatch.tap()
        let body = app.textViews["body"]
        XCTAssertTrue(body.waitForExistence(timeout: 5))
        app.typeText(" of steps")
        XCTAssertTrue((body.value as? String)?.contains("## The table of steps\n") == true)
    }

    /// Done with the cursor at the start: the reader has nowhere to scroll, and must not go on trying.
    @MainActor func testDoneAtTheStartOfALongNoteEnds() {
        let app = launch("-knode-welcomed", "-knode-demo", "-knode-open", "Note G")
        XCTAssertTrue(app.buttons["edit"].waitForExistence(timeout: 10))
        app.buttons["edit"].tap()
        XCTAssertTrue(app.textViews["body"].waitForExistence(timeout: 5))
        app.buttons["done"].tap()
        // A tap waits up to a minute for the animations of the app to end.
        let start = Date()
        app.buttons["note-menu"].firstMatch.tap()
        XCTAssertLessThan(Date().timeIntervalSince(start), 30)
    }

    /// Back goes one note at a time, also when the first one was opened from the list.
    @MainActor func testBackFromALinkGoesToTheNoteItWasIn() {
        let app = launch("-knode-welcomed", "-knode-demo")
        app.staticTexts["Note G"].firstMatch.tap()
        let link = app.links["Bernoulli"].firstMatch
        XCTAssertTrue(link.waitForExistence(timeout: 10))
        link.tap()
        XCTAssertTrue(app.navigationBars.buttons["Back"].firstMatch.waitForExistence(timeout: 5))
        XCTAssertTrue(link.waitForNonExistence(timeout: 5))
        app.navigationBars.buttons["Back"].firstMatch.tap()
        XCTAssertTrue(link.waitForExistence(timeout: 5))
    }

    @MainActor func testTheFirstLaunchWelcomes() {
        let app = launch()
        XCTAssertTrue(app.buttons["continue"].waitForExistence(timeout: 10))
        app.buttons["continue"].tap()
        XCTAssertTrue(app.buttons["new-space"].waitForExistence(timeout: 5))
        app.buttons["new-space"].tap()
        XCTAssertTrue(app.buttons["start"].waitForExistence(timeout: 5))
        app.buttons["start"].tap()
        XCTAssertTrue(app.staticTexts["Your memory starts here"].waitForExistence(timeout: 5))
    }

    @MainActor func testRecordingAsksForConsentFirst() {
        let app = launch("-knode-welcomed")
        app.buttons["record"].firstMatch.tap()
        XCTAssertTrue(app.buttons["I Understand"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["start-recording"].exists)
        app.buttons["I Understand"].tap()
        XCTAssertTrue(app.buttons["start-recording"].waitForExistence(timeout: 5))
    }

    /// A file goes from the note with a long press, and comes back with Undo.
    @MainActor func testAFileIsRemovedAndPutBack() {
        let app = launch("-knode-welcomed", "-knode-demo", "-knode-open", "Note G")
        let picture = app.buttons.matching(NSPredicate(format: "label ENDSWITH '.png' OR label ENDSWITH '.jpg'")).firstMatch
        XCTAssertTrue(picture.waitForExistence(timeout: 10))
        picture.press(forDuration: 1)
        XCTAssertTrue(app.buttons["Remove"].waitForExistence(timeout: 5))
        app.buttons["Remove"].tap()
        XCTAssertTrue(picture.waitForNonExistence(timeout: 5))
        app.buttons["toast-undo"].tap()
        XCTAssertTrue(picture.waitForExistence(timeout: 5))
    }

    /// On an iPad, held the wide way, the three columns show together.
    @MainActor func testTheColumnsOfAnIPad() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad)
        XCUIDevice.shared.orientation = .landscapeLeft
        defer { XCUIDevice.shared.orientation = .portrait }
        let app = launch("-knode-welcomed", "-knode-demo")
        let sidebar = app.staticTexts["All Notes"].firstMatch
        XCTAssertTrue(sidebar.waitForExistence(timeout: 10))
        app.buttons.containing(NSPredicate(format: "label BEGINSWITH 'Note G'")).firstMatch.tap()
        XCTAssertTrue(app.staticTexts["Linked from"].firstMatch.waitForExistence(timeout: 10) || app.scrollViews["reader"].exists)
        XCTAssertTrue(app.buttons["new-note"].firstMatch.exists)
        XCTAssertTrue(sidebar.exists)
        let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        shot.name = "ipad-columns"
        shot.lifetime = .keepAlways
        add(shot)
        // Command-N starts a note from anywhere.
        app.typeKey("n", modifierFlags: .command)
        XCTAssertTrue(app.textViews["body"].waitForExistence(timeout: 5))
    }

    @MainActor private func goBack(_ app: XCUIApplication) {
        let back = app.navigationBars.buttons.element(boundBy: 0)
        if UIDevice.current.userInterfaceIdiom == .phone, back.exists { back.tap() }
    }
}
