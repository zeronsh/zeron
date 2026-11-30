import XCTest

/// A localhost link in a reply opens the preview screen, never the phone's own
/// localhost and never Safari (plan §14 "Localhost trên mobile"). The demo
/// workspace has no direct connections, so its own answer is "can't connect
/// directly"; a debug build can stand in other answers (`-preview-fake`).
final class PreviewFlowTests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    private func launch(_ args: [String] = []) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-demo", "-fast", "-route", "chat:chat-cjk"] + args
        app.launch()
        return app
    }

    private func snapshot(_ app: XCUIApplication, _ name: String) {
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
    }

    private func tapLocalhostLink(_ app: XCUIApplication) {
        XCTAssertTrue(app.scrollViews["transcript"].waitForExistence(timeout: 10))
        let link = app.descendants(matching: .any).matching(NSPredicate(format: "identifier == 'transcript-link' AND value CONTAINS 'localhost:3000'")).firstMatch
        XCTAssertTrue(link.waitForExistence(timeout: 10), "localhost link exposed")
        for _ in 0..<4 where !link.isHittable { app.scrollViews["transcript"].swipeUp() }
        link.tap()
    }

    /// No direct connection on this device: the screen opens (it is not the
    /// old toast, and not Safari), says it can't connect directly after the
    /// grace period, and closes.
    func testLocalhostLinkOpensPreviewAndSaysWhyItCannotConnect() {
        let app = launch()
        tapLocalhostLink(app)
        let address = app.textFields["preview-address"]
        XCTAssertTrue(address.waitForExistence(timeout: 5), "preview screen opens")
        XCTAssertEqual(address.value as? String, "localhost:3000", "the link's own address, not the proxy's")
        XCTAssertFalse(app.buttons["OpenInSafariButton"].exists, "localhost must not open Safari")
        let title = app.staticTexts["preview-error-title"]
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        XCTAssertEqual(title.label, "Can't connect directly")
        XCTAssertTrue(app.buttons["preview-retry"].exists)
        snapshot(app, "preview-direct-blocked")
        app.buttons["preview-done"].tap()
        XCTAssertTrue(app.scrollViews["transcript"].waitForExistence(timeout: 5), "back in the transcript")
    }

    /// The dev server's port is gone from the device's catalog: the cause is
    /// named, with the port, and the retry button is there.
    func testNoServiceNamesThePort() {
        let app = launch(["-preview-fake", "noservice"])
        tapLocalhostLink(app)
        let title = app.staticTexts["preview-error-title"]
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        XCTAssertEqual(title.label, "Nothing is running on port 3000")
        XCTAssertTrue(app.buttons["preview-retry"].exists)
        // The back/forward/reload chrome is there, back and forward off.
        XCTAssertFalse(app.buttons["preview-back"].isEnabled)
        XCTAssertFalse(app.buttons["preview-forward"].isEnabled)
        snapshot(app, "preview-no-service")
    }

    /// Only localhost pages open here: another site typed in the address bar
    /// is refused instead of loaded.
    func testAddressBarRefusesOtherSites() {
        let app = launch(["-preview-fake", "noservice"])
        tapLocalhostLink(app)
        let address = app.textFields["preview-address"]
        XCTAssertTrue(address.waitForExistence(timeout: 5))
        address.tap()
        address.typeText("\u{8}" + "example.com\n")
        let toast = app.staticTexts["Only localhost pages open here"]
        XCTAssertTrue(toast.waitForExistence(timeout: 5), "refused with a reason")
    }

    /// Against a stand-in proxy and dev server on this Mac
    /// (scripts/ios/preview-fake-proxy.py <port> <hostname>): the page loads
    /// through the proxy, links inside it work, back and reload work, another
    /// localhost address is re-routed through the proxy, and a web link opens
    /// in the in-app browser. Skipped unless
    /// `TEST_RUNNER_ZERON_PREVIEW_PROXY=<port>:<hostname>` is set.
    func testPageLoadsThroughTheProxy() throws {
        let spec = try XCTUnwrap(ProcessInfo.processInfo.environment["ZERON_PREVIEW_PROXY"], "set TEST_RUNNER_ZERON_PREVIEW_PROXY")
        let app = launch(["-preview-fake", spec])
        tapLocalhostLink(app)
        let web = app.webViews.firstMatch
        XCTAssertTrue(web.staticTexts["Preview home"].waitForExistence(timeout: 15), "page came through the proxy")
        XCTAssertEqual(app.textFields["preview-address"].value as? String, "localhost:3000")
        snapshot(app, "preview-loaded")

        web.links["second page"].tap()
        XCTAssertTrue(web.staticTexts["Second page"].waitForExistence(timeout: 10))
        XCTAssertEqual(app.textFields["preview-address"].value as? String, "localhost:3000/two")
        XCTAssertTrue(app.buttons["preview-back"].isEnabled)
        app.buttons["preview-back"].tap()
        XCTAssertTrue(web.staticTexts["Preview home"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.buttons["preview-forward"].isEnabled)

        // A link to another localhost port goes back through the core.
        web.links["other localhost"].tap()
        XCTAssertTrue(web.staticTexts["Rerouted localhost"].waitForExistence(timeout: 10))

        app.buttons["preview-reload"].tap()
        XCTAssertTrue(web.staticTexts["Rerouted localhost"].waitForExistence(timeout: 10))

        app.buttons["preview-back"].tap()
        XCTAssertTrue(web.staticTexts["Preview home"].waitForExistence(timeout: 10))
        web.links["web"].tap()
        XCTAssertTrue(app.buttons["OpenInSafariButton"].waitForExistence(timeout: 15), "a web link opens in the in-app browser")
        snapshot(app, "preview-web-link")
    }

    /// The proxy moves to another port (the phone's listener was taken while
    /// suspended): the screen notices, asks again and opens the same page on
    /// the new port. Needs the stand-in proxy started as
    /// `REBIND_AFTER=6 scripts/ios/preview-fake-proxy.py <port> <hostname> <port file>`
    /// (it rebinds once, 6 s after the first connection) and
    /// `TEST_RUNNER_ZERON_PREVIEW_PROXY_MOVES=@<port file>:<hostname>`.
    func testFollowsAProxyThatMoved() throws {
        let spec = try XCTUnwrap(ProcessInfo.processInfo.environment["ZERON_PREVIEW_PROXY_MOVES"], "set TEST_RUNNER_ZERON_PREVIEW_PROXY_MOVES")
        let app = launch(["-preview-fake", spec])
        tapLocalhostLink(app)
        let web = app.webViews.firstMatch
        XCTAssertTrue(web.staticTexts["Preview home"].waitForExistence(timeout: 15))
        sleep(12)  // the rebind happens; the screen reloads on the new port
        XCTAssertTrue(web.staticTexts["Preview home"].waitForExistence(timeout: 10))
        web.links["second page"].tap()
        XCTAssertTrue(web.staticTexts["Second page"].waitForExistence(timeout: 15), "a link works on the new proxy port")
        snapshot(app, "preview-after-rebind")
    }
}
