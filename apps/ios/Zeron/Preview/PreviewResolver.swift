import Foundation

/// Where the preview asks "what do I load for this link, and through which
/// proxy port?" — the core's `previewTarget` in the app, replaceable in debug
/// builds of the demo workspace (which has no direct connections) so the
/// screen can be driven without a second computer.
struct PreviewResolver {
    var target: (_ chatId: String, _ url: String) -> Result<PreviewTarget, PreviewError>
    /// Direct-path failures the core has counted (a P2P connection that could
    /// not be made, a link that died); its growth during a load tells a
    /// blocked network from a dev server that hung up.
    var networkFailures: () -> UInt64

    static func core(_ client: CoreClient) -> PreviewResolver {
        PreviewResolver(
            target: { chat, url in
                do {
                    return .success(try client.previewTarget(chatId: chat, url: url))
                } catch let error as PreviewError {
                    return .failure(error)
                } catch {
                    return .failure(.DirectUnavailable)
                }
            },
            networkFailures: { client.previewNetworkFailures() }
        )
    }

    #if DEBUG
    /// `-preview-fake noservice` answers every link with "no service";
    /// `-preview-fake <proxyPort>:<hostname>` answers with a target through a
    /// proxy someone started on this Mac (the simulator shares its network,
    /// see scripts/ios/preview-fake-proxy.py). `<proxyPort>` may be `@<file>`:
    /// the port is read from that file at every ask, so a proxy that moved
    /// can be played.
    static func fake(arguments: [String]) -> PreviewResolver? {
        guard let at = arguments.firstIndex(of: "-preview-fake"), at + 1 < arguments.count else { return nil }
        let spec = arguments[at + 1]
        if spec == "noservice" {
            return PreviewResolver(target: { _, _ in .failure(.NoService) }, networkFailures: { 0 })
        }
        guard let colon = spec.lastIndex(of: ":") else { return nil }
        let portSpec = String(spec[..<colon])
        let hostname = String(spec[spec.index(after: colon)...])
        func port() -> UInt16? {
            if portSpec.hasPrefix("@") {
                let text = try? String(contentsOfFile: String(portSpec.dropFirst()), encoding: .utf8)
                return text.flatMap { UInt16($0.trimmingCharacters(in: .whitespacesAndNewlines)) }
            }
            return UInt16(portSpec)
        }
        guard port() != nil else { return nil }
        return PreviewResolver(
            target: { _, url in
                // 0 (a file that says the proxy is rebinding): no proxy yet.
                guard let port = port(), port != 0 else { return .failure(.DirectUnavailable) }
                // The link's path, query and fragment; its authority becomes the preview host.
                let rest = url.components(separatedBy: "://").last ?? url
                let tail = rest.firstIndex(where: { "/?#".contains($0) }).map { String(rest[$0...]) } ?? ""
                return .success(PreviewTarget(proxyPort: port, url: "http://\(hostname):\(port)\(tail)", hostname: hostname))
            },
            networkFailures: { 0 }
        )
    }
    #endif
}
