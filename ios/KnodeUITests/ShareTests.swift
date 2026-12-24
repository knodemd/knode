import XCTest

/// Saves a photo from the Photos app while Knode is closed, and finds it in Knode afterwards.
final class ShareTests: XCTestCase {
    @MainActor func testAPhotoSharedWithTheAppClosedArrives() {
        continueAfterFailure = false
        let words = "Seen in Lisbon \(Int.random(in: 1_000...9_999))"
        // The first launch makes the space that both open.
        let knode = XCUIApplication()
        knode.launchArguments = ["-AppleLanguages", "(en)"]
        knode.launch()
        if knode.buttons["continue"].waitForExistence(timeout: 5) {
            for step in ["continue", "new-space", "start"] {
                _ = knode.buttons[step].waitForExistence(timeout: 5)
                knode.buttons[step].tap()
            }
        }
        knode.terminate()

        let photos = XCUIApplication(bundleIdentifier: "com.apple.mobileslideshow")
        photos.launch()
        // Photos speaks the language of the simulator.
        let go = photos.buttons.matching(NSPredicate(format: "label IN {'Continue', 'Continuar'}")).firstMatch
        if go.waitForExistence(timeout: 5) { go.tap() }
        // The grid gives its photos no stable names, so the one in the middle of the first row. Photos
        // may still be loading them, or open on the photo of the last time.
        let share = photos.buttons.matching(NSPredicate(format: "label IN {'Share', 'Compartir'}")).firstMatch
        for _ in 0..<4 where !share.waitForExistence(timeout: 4) {
            photos.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.23)).tap()
        }
        XCTAssertTrue(share.waitForExistence(timeout: 4))
        share.tap()
        let target = photos.cells["Knode"].firstMatch
        XCTAssertTrue(target.waitForExistence(timeout: 10))
        target.tap()
        let save = photos.buttons["share-save"]
        XCTAssertTrue(save.waitForExistence(timeout: 20))
        let field = photos.descendants(matching: .any)["share-comment"].firstMatch
        field.tap()
        field.typeText(words)
        let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        shot.name = "share"
        shot.lifetime = .keepAlways
        add(shot)
        save.tap()
        XCTAssertTrue(save.waitForNonExistence(timeout: 20))

        knode.launch()
        XCTAssertTrue(knode.buttons.containing(NSPredicate(format: "label CONTAINS %@", words)).firstMatch.waitForExistence(timeout: 10))
    }
}
