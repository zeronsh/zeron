import Foundation


enum PreviewFailure: Equatable {
    case deviceOffline
    case noService
    case directBlocked
    case serverUnreachable
    case notLocalhost
}

enum PreviewStep: Equatable {
    case load(PreviewTarget)
    case retry(after: TimeInterval)
    case fail(PreviewFailure)
}

enum PreviewModel {
    static func delays(fast: Bool) -> [TimeInterval] {
        fast ? [0.3, 0.3] : [1, 2, 3, 4]
    }

    static func step(_ result: Result<PreviewTarget, PreviewError>, attempt: Int, delays: [TimeInterval]) -> PreviewStep {
        switch result {
        case .success(let target):
            return .load(target)
        case .failure(.NoService):
            return .fail(.noService)
        case .failure(let error):
            if attempt < delays.count { return .retry(after: delays[attempt]) }
            return .fail(error == .DeviceOffline ? .deviceOffline : .directBlocked)
        }
    }

    static func loadFailure(networkFailuresBefore: UInt64, now: UInt64) -> PreviewFailure {
        now > networkFailuresBefore ? .directBlocked : .serverUnreachable
    }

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

    static func normalized(_ text: String) -> String {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !trimmed.contains("://") else { return trimmed }
        if let colon = trimmed.firstIndex(of: ":"), trimmed[..<colon].allSatisfy({ $0.isLetter }), !trimmed.lowercased().hasPrefix("localhost") {
            return trimmed
        }
        return "http://" + trimmed
    }

    static let loopbackNames = ["localhost", "127.0.0.1", "[::1]", "::1", "0.0.0.0", "[::]"]

    static let loopbackBlockRules: String = {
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

    static func isLoopbackHost(_ host: String) -> Bool {
        var host = host.lowercased()
        if host.hasSuffix(".") { host.removeLast() }
        if host.hasPrefix("["), host.hasSuffix("]") { host = String(host.dropFirst().dropLast()) }
        if host == "localhost" || host == "::1" || host == "::" || host == "0.0.0.0" || host.hasPrefix("::ffff:") { return true }
        let parts = host.split(separator: ".", omittingEmptySubsequences: false)
        return parts.count == 4 && parts[0] == "127" && parts.allSatisfy { UInt8($0) != nil }
    }

    static func serviceport(of url: String, classified port: UInt16) -> UInt16? {
        guard let host = URL(string: url)?.host, isLoopbackHost(host) else { return nil }
        return port
    }

    static func display(_ url: URL?, ports: [String: UInt16], proxyPort: UInt16? = nil) -> String {
        guard let url, let host = url.host else { return url?.absoluteString ?? "" }
        let path = pathAndMore(url)
        if let port = ports[trimmed(host)] { return "localhost:\(port)\(path)" }
        var authority = host
        if let port = url.port, UInt16(exactly: port) != proxyPort { authority += ":\(port)" }
        return authority + path
    }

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
