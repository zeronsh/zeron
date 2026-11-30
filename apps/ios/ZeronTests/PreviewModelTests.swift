import WebKit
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
        let ports = ["mac.proj.localhost": UInt16(3000), "api.proj.localhost": 4000]
        let home = URL(string: "http://mac.proj.localhost:49152/a/b?x=1#top")
        XCTAssertEqual(PreviewModel.display(home, ports: ports, proxyPort: 49152), "localhost:3000/a/b?x=1#top")
        XCTAssertEqual(PreviewModel.display(URL(string: "http://mac.proj.localhost:49152/"), ports: ports, proxyPort: 49152), "localhost:3000")
        // A second service has its own port.
        XCTAssertEqual(PreviewModel.display(URL(string: "http://api.proj.localhost:49152/v1"), ports: ports, proxyPort: 49152), "localhost:4000/v1")
        // A host whose link port is unknown shows by name, without the proxy's port.
        XCTAssertEqual(PreviewModel.display(URL(string: "http://web.proj.localhost:49152/v1"), ports: ports, proxyPort: 49152), "web.proj.localhost/v1")
        // Before any page: the link as written.
        XCTAssertEqual(PreviewModel.display(URL(string: "http://localhost:3000/x"), ports: [:]), "localhost:3000/x")
    }

    /// Copy Link never writes a link without the port it came from.
    func testCopiedLinksCarryTheServicePort() {
        let ports = ["mac.proj.localhost": UInt16(3000), "api.proj.localhost": 4000]
        XCTAssertEqual(PreviewModel.shareable(URL(string: "http://mac.proj.localhost:49152/a?x=1"), ports: ports), "http://localhost:3000/a?x=1")
        XCTAssertEqual(PreviewModel.shareable(URL(string: "http://api.proj.localhost.:49152/"), ports: ports), "http://localhost:4000")
        // Port unknown: the URL as loaded, not a portless link.
        XCTAssertEqual(PreviewModel.shareable(URL(string: "http://web.proj.localhost:49152/v1"), ports: ports), "http://web.proj.localhost:49152/v1")
    }

    /// A load that failed to connect, then the core's first ask answers at
    /// once with the same port: the failure is further along, and the counter
    /// says whose. A retried ask that now succeeds is a recovery: load again.
    func testSamePortAfterALoadErrorFailsOnlyForTheFirstAsk() {
        let load = PreviewStep.load(target)
        XCTAssertEqual(PreviewModel.afterLoadError(load, attempt: 0, proxyPortUnchanged: true, failuresBefore: 1, failuresNow: 2), .fail(.directBlocked))
        XCTAssertEqual(PreviewModel.afterLoadError(load, attempt: 0, proxyPortUnchanged: true, failuresBefore: 1, failuresNow: 1), .fail(.serverUnreachable))
        // The device was "offline" for a few seconds, then came back on the same port.
        for attempt in 1...4 {
            XCTAssertEqual(PreviewModel.afterLoadError(load, attempt: attempt, proxyPortUnchanged: true, failuresBefore: 1, failuresNow: 2), load)
        }
        // The proxy moved: load on the new port.
        XCTAssertEqual(PreviewModel.afterLoadError(load, attempt: 0, proxyPortUnchanged: false, failuresBefore: 1, failuresNow: 2), load)
        // Errors and retries pass through.
        XCTAssertEqual(PreviewModel.afterLoadError(.retry(after: 1), attempt: 0, proxyPortUnchanged: true, failuresBefore: 0, failuresNow: 0), .retry(after: 1))
        XCTAssertEqual(PreviewModel.afterLoadError(.fail(.noService), attempt: 0, proxyPortUnchanged: true, failuresBefore: 0, failuresNow: 0), .fail(.noService))
    }

    /// The rule list that keeps IP-literal loopback addresses out of the page
    /// is valid for WebKit (it would silently not apply otherwise).
    func testTheLoopbackBlockListCompiles() {
        let done = expectation(description: "compiled")
        WKContentRuleListStore.default().compileContentRuleList(forIdentifier: "zeron-preview-loopback-test", encodedContentRuleList: PreviewModel.loopbackBlockRules) { list, error in
            XCTAssertNotNil(list, "\(String(describing: error))")
            done.fulfill()
        }
        wait(for: [done], timeout: 10)
    }

    /// Only a real loopback address names a service's port; a preview host
    /// at the proxy's (or the desktop's) port does not.
    func testOnlyARealLoopbackHostNamesAServicePort() {
        XCTAssertEqual(PreviewModel.serviceport(of: "http://localhost:3000/x", classified: 3000), 3000)
        XCTAssertEqual(PreviewModel.serviceport(of: "http://LOCALHOST.:3000", classified: 3000), 3000)
        XCTAssertEqual(PreviewModel.serviceport(of: "http://127.0.0.1:8080", classified: 8080), 8080)
        XCTAssertEqual(PreviewModel.serviceport(of: "http://[::1]:5173/", classified: 5173), 5173)
        XCTAssertEqual(PreviewModel.serviceport(of: "http://0.0.0.0:4000", classified: 4000), 4000)
        XCTAssertNil(PreviewModel.serviceport(of: "http://mac.proj.localhost:49152/a", classified: 49152))
        XCTAssertNil(PreviewModel.serviceport(of: "http://app.localhost:7331", classified: 7331))
        XCTAssertNil(PreviewModel.serviceport(of: "http://127.0.0.1.evil.localhost:80", classified: 80))
        XCTAssertFalse(PreviewModel.isLoopbackHost("127.0.0.1.example.com"))
    }

    func testLoopbackNamesGoToTheProxy() {
        for name in ["localhost", "127.0.0.1", "[::1]", "0.0.0.0"] { XCTAssertTrue(PreviewModel.loopbackNames.contains(name), name) }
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
