import XCTest

final class ScrollPerformanceTests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    private func launchLab(_ extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-lab", "-turns", "300"] + extra
        app.launch()
        XCTAssertTrue(app.scrollViews.firstMatch.waitForExistence(timeout: 10))
        return app
    }

    func testFlingLongTranscript() {
        let app = launchLab()
        let list = app.scrollViews.firstMatch
        let options = XCTMeasureOptions()
        options.invocationOptions = [.manuallyStop]
        measure(metrics: [XCTOSSignpostMetric.scrollingAndDecelerationMetric], options: options) {
            list.swipeDown(velocity: .fast)
            list.swipeDown(velocity: .fast)
            list.swipeUp(velocity: .fast)
            list.swipeUp(velocity: .fast)
            stopMeasuring()
        }
    }

    func testScrollWhileStreaming() {
        let app = launchLab(["-autostream"])
        let list = app.scrollViews.firstMatch
        let options = XCTMeasureOptions()
        options.invocationOptions = [.manuallyStop]
        options.iterationCount = 3
        measure(metrics: [XCTOSSignpostMetric.scrollingAndDecelerationMetric], options: options) {
            list.swipeDown(velocity: .slow)
            list.swipeUp(velocity: .fast)
            stopMeasuring()
        }
    }

    func testHitchRatioInApp() throws {
        let app = XCUIApplication()
        app.launchArguments = ["-lab", "-turns", "300", "-bench"]
        app.launch()
        Thread.sleep(forTimeInterval: 32)
        let result = app.staticTexts["bench-result"]
        XCTAssertTrue(result.waitForExistence(timeout: 30))
        var json = result.label
        for _ in 0..<20 where !json.contains("streaming") {
            Thread.sleep(forTimeInterval: 2)
            json = result.label
        }
        let attachment = XCTAttachment(string: json)
        attachment.name = "bench.json"
        attachment.lifetime = .keepAlways
        add(attachment)
        print("BENCH \(json)")
        let parsed = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: [String: Double]])
        for (phase, metrics) in parsed where !phase.hasSuffix("Perf") {
            XCTAssertLessThan(metrics["hitchRatioMsPerS"] ?? 99, 5, "\(phase) hitch ratio")
        }
    }

    func testLaunchIntoLongTranscript() {
        measure(metrics: [XCTApplicationLaunchMetric(waitUntilResponsive: true)]) {
            let app = XCUIApplication()
            app.launchArguments = ["-lab", "-turns", "300"]
            app.launch()
        }
    }
}
