import XCTest

/// A file link in a reply opens the read-only viewer on the chat's computer
/// (the demo host's disk: crates/client/src/demo/files.rs), at its line, with
/// its range highlighted.
final class FileViewerTests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    private func launch() -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-demo", "-fast", "-route", "chat:chat-oklch"]
        app.launch()
        return app
    }

    private func snapshot(_ app: XCUIApplication, _ name: String) {
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
    }

    /// Tap the reply's link whose target contains `target`.
    private func openLink(_ app: XCUIApplication, _ target: String) {
        XCTAssertTrue(app.scrollViews["transcript"].waitForExistence(timeout: 10))
        let link = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier == 'transcript-link' AND value == %@", target)).firstMatch
        XCTAssertTrue(link.waitForExistence(timeout: 10), "\(target) exposed")
        for _ in 0..<4 where !link.isHittable { app.scrollViews["transcript"].swipeUp() }
        link.tap()
    }

    private func line(_ app: XCUIApplication, _ number: Int) -> XCUIElement {
        app.cells["file-line-\(number)"]
    }

    private func marked(_ app: XCUIApplication, _ number: Int) -> Bool {
        line(app, number).value as? String == "Highlighted"
    }

    private func close(_ app: XCUIApplication) {
        app.buttons["file-viewer-done"].tap()
        XCTAssertTrue(app.scrollViews["transcript"].waitForExistence(timeout: 5))
    }

    private func notice(_ app: XCUIApplication, is title: String, file: StaticString = #filePath, line: UInt = #line) {
        let heading = app.staticTexts["file-viewer-title"]
        XCTAssertTrue(heading.waitForExistence(timeout: 8), file: file, line: line)
        XCTAssertEqual(heading.label, title, file: file, line: line)
    }

    func testLinkOpensOnItsLine() {
        let app = launch()
        openLink(app, "crates/mobile/src/layout/markdown.rs:6")
        XCTAssertTrue(line(app, 6).waitForExistence(timeout: 8), "the file's text shows")
        XCTAssertEqual(line(app, 6).value as? String, "Highlighted")
        XCTAssertFalse(marked(app, 7), "only the linked line")
        XCTAssertTrue(line(app, 6).label.contains("pub fn classify"), line(app, 6).label)
        snapshot(app, "file-viewer-line")
        close(app)
    }

    func testRangeHighlightsEveryLineOfIt() {
        let app = launch()
        openLink(app, "crates/mobile/src/layout/markdown.rs:13-15")
        XCTAssertTrue(line(app, 13).waitForExistence(timeout: 8))
        for n in 13...15 { XCTAssertEqual(line(app, n).value as? String, "Highlighted", "line \(n)") }
        XCTAssertFalse(marked(app, 12))
        close(app)
    }

    /// A file longer than the screen scrolls to the line, not to the top.
    func testLongFileJumpsToTheLine() {
        let app = launch()
        openLink(app, "crates/mobile/src/long.rs:80-84")
        let target = line(app, 80)
        XCTAssertTrue(target.waitForExistence(timeout: 8))
        XCTAssertTrue(target.isHittable, "the line is on screen")
        for n in 80...84 { XCTAssertEqual(line(app, n).value as? String, "Highlighted", "line \(n)") }
        XCTAssertFalse(line(app, 1).isHittable, "the top of the file is scrolled away")
        snapshot(app, "file-viewer-jump")
        close(app)
    }

    /// `\r\n` and bare `\n` lines in one file: every `\n` is a line, as the
    /// core numbers them, and none shows a stray `\r`.
    func testMixedLineEndingsAreOneLineEach() {
        let app = launch()
        openLink(app, "crates/mobile/src/mixed.rs:6")
        XCTAssertTrue(line(app, 6).waitForExistence(timeout: 8))
        XCTAssertTrue(marked(app, 6))
        XCTAssertEqual(line(app, 6).label, "Line 6:     2")
        XCTAssertFalse(marked(app, 5))
        XCTAssertEqual(line(app, 1).label, "Line 1: // mixed endings")
        XCTAssertEqual(line(app, 7).label, "Line 7: }")
        XCTAssertFalse(line(app, 8).exists, "the trailing newline starts no line")
        close(app)
    }

    func testSymlinkReadsAsItsTarget() {
        let app = launch()
        openLink(app, "CLAUDE.md")
        XCTAssertTrue(line(app, 1).waitForExistence(timeout: 8))
        XCTAssertTrue(line(app, 1).label.contains("# Zeron"), line(app, 1).label)
        close(app)
    }

    func testFileOutsideTheFolderOpens() {
        let app = launch()
        openLink(app, "/tmp/build.log:2")
        XCTAssertTrue(line(app, 2).waitForExistence(timeout: 8))
        XCTAssertEqual(line(app, 2).value as? String, "Highlighted")
        XCTAssertTrue(line(app, 2).label.contains("error[E0308]"), line(app, 2).label)
        close(app)
    }

    /// A picture is drawn, not described: fitted, captioned, and zoomable
    /// with a double-tap. (The demo host's `assets/screenshot.png` is a real
    /// 96×64 PNG; `assets/logo.png` is zeros and stays "Binary file".)
    func testPictureOpensAsImage() {
        let app = launch()
        openLink(app, "assets/screenshot.png")
        let image = app.images["file-viewer-image"]
        XCTAssertTrue(image.waitForExistence(timeout: 10), "the picture shows")
        XCTAssertEqual(image.label, "screenshot.png")
        XCTAssertFalse(app.staticTexts["file-viewer-title"].exists, "no \"Binary file\" notice")
        let caption = app.staticTexts["file-viewer-caption"]
        XCTAssertTrue(caption.waitForExistence(timeout: 5))
        XCTAssertTrue(caption.label.contains("96 × 64"), caption.label)
        XCTAssertTrue(caption.label.contains("PNG"), caption.label)
        snapshot(app, "file-viewer-image")

        // Fitted to the screen's width (a 96×64 picture is scaled up), and a
        // double-tap zooms in on it.
        let fitted = image.frame.width
        XCTAssertGreaterThan(fitted, 200, "fitted to the screen, not left at 96 points")
        image.doubleTap()
        let zoomed = NSPredicate { _, _ in image.frame.width > fitted * 1.5 }
        wait(for: [expectation(for: zoomed, evaluatedWith: nil)], timeout: 5)
        snapshot(app, "file-viewer-image-zoomed")
        image.doubleTap()
        let back = NSPredicate { _, _ in abs(image.frame.width - fitted) < 2 }
        wait(for: [expectation(for: back, evaluatedWith: nil)], timeout: 5)
        close(app)
    }

    func testFilesThatCannotBeShownSayWhy() {
        let app = launch()
        for (target, title) in [
            ("src/missing.rs", "File not found"),
            ("assets/logo.png", "Binary file"),
            ("target/debug/zeron", "Too large to preview"),
            ("docs/latest", "Not a file"),
        ] {
            openLink(app, target)
            notice(app, is: title)
            snapshot(app, "file-viewer-\(title)")
            close(app)
        }
    }
}
