import XCTest

final class TransitionTourTests: XCTestCase {
    func testTour() {
        let app = XCUIApplication()
        app.launchArguments = ["-demo"]
        app.launch()
        XCTAssertTrue(app.staticTexts["Sessions"].waitForExistence(timeout: 10))
        sleep(1)
        app.cells.matching(identifier: "session-chat-cjk").firstMatch.tap()
        XCTAssertTrue(app.scrollViews["transcript"].waitForExistence(timeout: 5))
        sleep(2)
        app.navigationBars.buttons.element(boundBy: 0).tap()
        sleep(2)
        app.buttons["bottom-settings"].tap()
        sleep(1)
        app.navigationBars["Settings"].buttons.firstMatch.tap()
        sleep(1)
        let list = app.collectionViews.firstMatch
        list.swipeUp(velocity: .slow)
        sleep(1)
        list.swipeDown(velocity: .slow)
        sleep(1)
        app.buttons["new-session"].tap()
        sleep(2)
        app.navigationBars["New Session"].buttons.firstMatch.tap()
        sleep(2)
    }
}

extension TransitionTourTests {
    func testPushPop() {
        let app = XCUIApplication()
        app.launchArguments = ["-demo"]
        app.launch()
        XCTAssertTrue(app.staticTexts["Sessions"].waitForExistence(timeout: 10))
        sleep(1)
        app.cells.matching(identifier: "session-chat-cjk").firstMatch.tap()
        sleep(2)
        app.navigationBars.buttons.element(boundBy: 0).tap()
        sleep(2)
    }
}
