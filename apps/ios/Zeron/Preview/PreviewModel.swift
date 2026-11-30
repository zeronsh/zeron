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

    /// What the address bar shows for a loaded URL: the preview host stands
    /// for the link's `localhost:<port>` (the proxy port in the real URL
    /// changes and means nothing to the reader), other hosts show as written
    /// (with their port, unless it is the proxy's).
    static func display(_ url: URL?, primaryHostname: String?, primaryPort: UInt16?, proxyPort: UInt16? = nil) -> String {
        guard let url, let host = url.host else { return url?.absoluteString ?? "" }
        var path = url.path
        if let query = url.query { path += "?" + query }
        if let fragment = url.fragment { path += "#" + fragment }
        if path == "/" { path = "" }
        if let primaryHostname, host.caseInsensitiveCompare(primaryHostname) == .orderedSame, let primaryPort {
            return "localhost:\(primaryPort)\(path)"
        }
        var authority = host
        if let port = url.port, UInt16(exactly: port) != proxyPort { authority += ":\(port)" }
        return authority + path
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
