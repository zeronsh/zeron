import XCTest
@testable import Zeron

/// What the localhost preview decides from the core's answers (the screen
/// itself is covered by ZeronUITests/PreviewFlowTests).
final class PreviewModelTests: XCTestCase {
    private let target = PreviewTarget(proxyPort: 49152, url: "http://mac.proj.localhost:49152/a", hostname: "mac.proj.localhost")
    private let delays: [TimeInterval] = [1, 2, 3, 4]

    func testATargetLoads() {
        XCTAssertEqual(PreviewModel.step(.success(target), attempt: 0, delays: delays), .load(target))
        XCTAssertEqual(PreviewModel.step(.success(target), attempt: 3, delays: delays), .load(target))
    }

    /// Right after signaling reconnects "offline" can be wrong for a few
    /// seconds: it is retried on the schedule, and only then shown.
    func testOfflineIsRetriedBeforeItIsShown() {
        for attempt in 0..<delays.count {
            XCTAssertEqual(PreviewModel.step(.failure(.DeviceOffline), attempt: attempt, delays: delays), .retry(after: delays[attempt]))
        }
        XCTAssertEqual(PreviewModel.step(.failure(.DeviceOffline), attempt: delays.count, delays: delays), .fail(.deviceOffline))
    }

    /// No proxy yet (it is rebinding) is not final either; when it is, the
    /// cause is the network's.
    func testDirectUnavailableIsRetriedThenBlamedOnTheNetwork() {
        XCTAssertEqual(PreviewModel.step(.failure(.DirectUnavailable), attempt: 0, delays: delays), .retry(after: 1))
        XCTAssertEqual(PreviewModel.step(.failure(.DirectUnavailable), attempt: 4, delays: delays), .fail(.directBlocked))
    }

    /// The device is online and its catalog lacks the port: final at once.
    func testNoServiceIsFinalAtOnce() {
        XCTAssertEqual(PreviewModel.step(.failure(.NoService), attempt: 0, delays: delays), .fail(.noService))
    }

    func testAFailedLoadIsBlamedOnTheNetworkOnlyWhenTheCoreCountedOne() {
        XCTAssertEqual(PreviewModel.loadFailure(networkFailuresBefore: 2, now: 3), .directBlocked)
        XCTAssertEqual(PreviewModel.loadFailure(networkFailuresBefore: 2, now: 2), .serverUnreachable)
    }

    func testOnlyConnectionErrorsAreFailures() {
        XCTAssertTrue(PreviewModel.isConnectionError(URLError(.cannotConnectToHost)))
        XCTAssertTrue(PreviewModel.isConnectionError(URLError(.networkConnectionLost)))
        XCTAssertFalse(PreviewModel.isConnectionError(URLError(.cancelled)))
        XCTAssertFalse(PreviewModel.isConnectionError(NSError(domain: "WebKitErrorDomain", code: 102)))
    }

    func testTypedAddresses() {
        XCTAssertEqual(PreviewModel.normalized("localhost:3000/x"), "http://localhost:3000/x")
        XCTAssertEqual(PreviewModel.normalized(" 127.0.0.1:8080 "), "http://127.0.0.1:8080")
        XCTAssertEqual(PreviewModel.normalized("app.localhost:3000"), "http://app.localhost:3000")
        XCTAssertEqual(PreviewModel.normalized("https://example.com"), "https://example.com")
        // A scheme without `//` stays as written, for the caller to refuse.
        XCTAssertEqual(PreviewModel.normalized("javascript:alert(1)"), "javascript:alert(1)")
        XCTAssertEqual(PreviewModel.normalized("  "), "")
    }

    func testTheAddressBarShowsTheLinkNotTheProxy() {
        let home = URL(string: "http://mac.proj.localhost:49152/a/b?x=1#top")
        XCTAssertEqual(PreviewModel.display(home, primaryHostname: "mac.proj.localhost", primaryPort: 3000, proxyPort: 49152), "localhost:3000/a/b?x=1#top")
        XCTAssertEqual(PreviewModel.display(URL(string: "http://mac.proj.localhost:49152/"), primaryHostname: "mac.proj.localhost", primaryPort: 3000, proxyPort: 49152), "localhost:3000")
        // Another preview host shows by name, without the proxy's port.
        XCTAssertEqual(PreviewModel.display(URL(string: "http://api.proj.localhost:49152/v1"), primaryHostname: "mac.proj.localhost", primaryPort: 3000, proxyPort: 49152), "api.proj.localhost/v1")
        // Before any page: the link as written.
        XCTAssertEqual(PreviewModel.display(URL(string: "http://localhost:3000/x"), primaryHostname: nil, primaryPort: 3000), "localhost:3000/x")
    }

    func testEveryCauseHasItsOwnWords() {
        let causes: [PreviewFailure] = [.deviceOffline, .noService, .directBlocked, .serverUnreachable, .notLocalhost]
        let titles = causes.map { PreviewModel.message($0, device: "Studio Mac", port: 3000).title }
        XCTAssertEqual(Set(titles).count, causes.count)
        XCTAssertEqual(PreviewModel.message(.deviceOffline, device: "Studio Mac", port: nil).title, "Studio Mac is offline")
        XCTAssertEqual(PreviewModel.message(.noService, device: nil, port: 3000).title, "Nothing is running on port 3000")
        XCTAssertTrue(PreviewModel.message(.directBlocked, device: "Studio Mac", port: nil).detail.contains("block direct connections"))
    }
}
