import Foundation

/// What the in-app localhost preview decides, apart from any UI so it can be
/// tested (plan §14 "Localhost trên mobile"). The core owns the facts — which
/// device hosts the chat, which service listens, where the phone's own proxy
/// is — and `previewTarget` answers; this file only turns answers and load
/// errors into "load it", "try again shortly" or "say why not".

/// Why a page can't be shown, by cause. P2P only (plan §11): no relay, so a
/// network that blocks direct connections is its own cause.
enum PreviewFailure: Equatable {
    /// The computer running the chat isn't reachable right now.
    case deviceOffline
    /// Nothing listens on the link's port any more (the dev server stopped).
    case noService
    /// No direct connection could be made, or the link died: the network
    /// (cellular/CGNAT, office Wi-Fi) is probably blocking peer-to-peer, or
    /// the phone's own preview proxy isn't running.
    case directBlocked
    /// The direct link is fine but the dev server hung up or never answered.
    case serverUnreachable
    /// The address isn't a localhost page of the chat's computer.
    case notLocalhost
}

/// The next move after asking the core for a target.
enum PreviewStep: Equatable {
    case load(PreviewTarget)
    /// Not a final answer yet: ask again after this many seconds.
    case retry(after: TimeInterval)
    case fail(PreviewFailure)
}

enum PreviewModel {
    /// Seconds to wait before each further ask while the core says the device
    /// is offline or direct connections aren't ready. Right after signaling
    /// reconnects "offline" can be wrong for a few seconds (the room's
    /// catalogs arrive after the socket), so it is never final on the first
    /// answer. About ten seconds in all; short under `-fast` (UI tests).
    static func delays(fast: Bool) -> [TimeInterval] {
        fast ? [0.3, 0.3] : [1, 2, 3, 4]
    }

    /// `attempt` counts the asks already answered with a not-yet-final error
    /// for this navigation (0 on the first answer).
    static func step(_ result: Result<PreviewTarget, PreviewError>, attempt: Int, delays: [TimeInterval]) -> PreviewStep {
        switch result {
        case .success(let target):
            return .load(target)
        case .failure(.NoService):
            // The device is online and its catalog has no such port: final.
            return .fail(.noService)
        case .failure(let error):
            if attempt < delays.count { return .retry(after: delays[attempt]) }
            return .fail(error == .DeviceOffline ? .deviceOffline : .directBlocked)
        }
    }

    /// A page that failed to load through a working proxy: the core's counter
    /// of failed direct paths grew ⇒ the network, otherwise the dev server.
    static func loadFailure(networkFailuresBefore: UInt64, now: UInt64) -> PreviewFailure {
        now > networkFailuresBefore ? .directBlocked : .serverUnreachable
    }

    /// A load error that means "could not reach it" (as opposed to the user
    /// leaving, or a navigation we cancelled ourselves).
    static func isConnectionError(_ error: Error) -> Bool {
        let e = error as NSError
        guard e.domain == NSURLErrorDomain else { return false }
        switch e.code {
        case NSURLErrorCancelled:
            return false
        default:
            return true
        }
    }

    /// A user-typed address: a bare `localhost:3000/x` gets `http://`. Only
    /// `http` goes through the proxy; anything with another scheme is returned
    /// as written so the caller rejects it.
    static func normalized(_ text: String) -> String {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !trimmed.contains("://") else { return trimmed }
        // `javascript:`, `mailto:` and friends have a scheme without `//`.
        if let colon = trimmed.firstIndex(of: ":"), trimmed[..<colon].allSatisfy({ $0.isLetter }), !trimmed.lowercased().hasPrefix("localhost") {
            return trimmed
        }
        return "http://" + trimmed
    }

    /// Loopback names that are also sent to the proxy (it refuses every one
    /// that is not a catalog preview host), so a page's own subresources aimed
    /// at `127.0.0.1` / `[::1]` / `localhost` never reach this phone's loopback.
    static let loopbackNames = ["localhost", "127.0.0.1", "[::1]", "::1", "0.0.0.0", "[::]"]

    /// `matchDomains` is by domain name: an address typed as an IP literal
    /// (`http://127.0.0.1:3000/x` in a page's `<img>`) is not matched and
    /// would connect to this phone's own loopback. A content rule list in the
    /// webview blocks every load of one, whatever the frame.
    static let loopbackBlockRules: String = {
        // One rule per scheme family: WebSocket loads (`ws(s)://`) are a
        // separate trigger from page loads, and went around the proxy too.
        let addresses = [
            #"127\.[0-9]+\.[0-9]+\.[0-9]+[:/]"#,
            #"0\.0\.0\.0[:/]"#,
            #"\[::1\][:/]"#,
            #"\[::\][:/]"#,
            #"\[::ffff:"#,
        ]
        let patterns = ["^https?://", "^wss?://"].flatMap { scheme in addresses.map { scheme + $0 } }
        let rules = patterns.map { ["trigger": ["url-filter": $0], "action": ["type": "block"]] }
        let data = try! JSONSerialization.data(withJSONObject: rules)
        return String(decoding: data, as: UTF8.self)
    }()

    /// Whether `host` (a URL's host, brackets optional) is a real loopback
    /// address — `localhost` or an IP literal — as opposed to a preview name
    /// (`<device>.<project>.localhost`).
    static func isLoopbackHost(_ host: String) -> Bool {
        var host = host.lowercased()
        if host.hasSuffix(".") { host.removeLast() }
        if host.hasPrefix("["), host.hasSuffix("]") { host = String(host.dropFirst().dropLast()) }
        if host == "localhost" || host == "::1" || host == "::" || host == "0.0.0.0" || host.hasPrefix("::ffff:") { return true }
        let parts = host.split(separator: ".", omittingEmptySubsequences: false)
        return parts.count == 4 && parts[0] == "127" && parts.allSatisfy { UInt8($0) != nil }
    }

    /// The service port a link names: `classified` (the core's port for the
    /// URL) only when the URL's host is a real loopback address. A preview
    /// host's port is the proxy's (or the desktop's), not a service's.
    static func serviceport(of url: String, classified port: UInt16) -> UInt16? {
        guard let host = URL(string: url)?.host, isLoopbackHost(host) else { return nil }
        return port
    }

    /// What the address bar shows: a preview host stands for the
    /// `localhost:<port>` the link named (`ports`, by lowercase hostname; the
    /// proxy port in the real URL changes and means nothing to the reader).
    /// A host whose link port is unknown shows by name, without the proxy's
    /// port; other hosts show as written.
    static func display(_ url: URL?, ports: [String: UInt16], proxyPort: UInt16? = nil) -> String {
        guard let url, let host = url.host else { return url?.absoluteString ?? "" }
        let path = pathAndMore(url)
        if let port = ports[trimmed(host)] { return "localhost:\(port)\(path)" }
        var authority = host
        if let port = url.port, UInt16(exactly: port) != proxyPort { authority += ":\(port)" }
        return authority + path
    }

    /// The link to copy for the page on screen: `http://localhost:<port>/…`
    /// when the link's port is known. Otherwise the URL as loaded (it names
    /// the proxy's port; better than a link without any port, which points
    /// nowhere).
    static func shareable(_ url: URL?, ports: [String: UInt16]) -> String? {
        guard let url, let host = url.host else { return nil }
        guard let port = ports[trimmed(host)] else { return url.absoluteString }
        return "http://localhost:\(port)\(pathAndMore(url))"
    }

    private static func trimmed(_ host: String) -> String {
        var host = host.lowercased()
        if host.hasSuffix(".") { host.removeLast() }
        return host
    }

    private static func pathAndMore(_ url: URL) -> String {
        var path = url.path
        if let query = url.query { path += "?" + query }
        if let fragment = url.fragment { path += "#" + fragment }
        return path == "/" ? "" : path
    }

    /// An ask that followed a load which failed to connect: the same proxy
    /// port means the problem is further along (the counter says where), but
    /// only when the first ask after the failure answers at once. Once an ask
    /// has been retried (`attempt > 0`) the core's answer had been wrong or
    /// not final, so the link has just recovered: load again.
    static func afterLoadError(_ step: PreviewStep, attempt: Int, proxyPortUnchanged: Bool, failuresBefore: UInt64, failuresNow: UInt64) -> PreviewStep {
        guard case .load = step, attempt == 0, proxyPortUnchanged else { return step }
        return .fail(loadFailure(networkFailuresBefore: failuresBefore, now: failuresNow))
    }

    struct Message: Equatable {
        let title: String
        let detail: String
        let symbol: String
    }

    static func message(_ failure: PreviewFailure, device: String?, port: UInt16?) -> Message {
        let machine = device ?? "that computer"
        switch failure {
        case .deviceOffline:
            return Message(
                title: "\(machine) is offline",
                detail: "Zeron can't reach it right now. Check that it's awake and online, then try again.",
                symbol: "desktopcomputer.trianglebadge.exclamationmark"
            )
        case .noService:
            let where_ = port.map { "port \($0)" } ?? "that port"
            return Message(
                title: "Nothing is running on \(where_)",
                detail: "The dev server on \(machine) may have stopped. Start it again, then retry.",
                symbol: "bolt.slash"
            )
        case .directBlocked:
            return Message(
                title: "Can't connect directly",
                detail: "Your network may block direct connections to \(machine) (some cellular and office Wi-Fi do). Try another network, or the same Wi-Fi as \(machine).",
                symbol: "wifi.exclamationmark"
            )
        case .serverUnreachable:
            return Message(
                title: "\(machine) didn't answer",
                detail: "The connection works, but the dev server closed it or didn't respond. Check that it's still running.",
                symbol: "server.rack"
            )
        case .notLocalhost:
            return Message(
                title: "Only localhost pages open here",
                detail: "This preview shows pages served on \(machine). Use the browser for other sites.",
                symbol: "network.slash"
            )
        }
    }
}
