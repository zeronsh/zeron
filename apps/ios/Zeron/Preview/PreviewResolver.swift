import Foundation

struct PreviewResolver {
    var target: (_ chatId: String, _ url: String) -> Result<PreviewTarget, PreviewError>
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
                guard let port = port(), port != 0 else { return .failure(.DirectUnavailable) }
                let rest = url.components(separatedBy: "://").last ?? url
                let tail = rest.firstIndex(where: { "/?#".contains($0) }).map { String(rest[$0...]) } ?? ""
                return .success(PreviewTarget(proxyPort: port, url: "http://\(hostname):\(port)\(tail)", hostname: hostname))
            },
            networkFailures: { 0 }
        )
    }
    #endif
}
