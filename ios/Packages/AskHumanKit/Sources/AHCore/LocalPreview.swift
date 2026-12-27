import Foundation
import AHProtocol

public struct LocalPreviewTarget: Sendable {
    /// Physical iOS Network.framework hard-bypasses bare `localhost` and numeric loopback
    /// in `NWProxyConfig`, whereas RFC 6761 `.localhost` subdomains route through HTTP CONNECT.
    public static let proxyHost = "mac.localhost"
    public let url: URL
    public let port: UInt16

    public static func isLoopback(_ url: URL) -> Bool {
        guard let host = url.host(percentEncoded: false)?.lowercased() else { return false }
        return ["localhost", proxyHost, "127.0.0.1", "[::1]", "::1"].contains(host)
    }

    public init?(_ url: URL) {
        guard Self.isLoopback(url), let scheme = url.scheme?.lowercased(),
              scheme == "http" || scheme == "https",
              var parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
              parts.user == nil, parts.password == nil,
              let port = UInt16(exactly: parts.port ?? (scheme == "https" ? 443 : 80)), port > 0 else { return nil }
        parts.host = Self.proxyHost
        guard let canonical = parts.url else { return nil }
        self.url = canonical
        self.port = port
    }
}

/// A CONNECT stream. A nonzero port opens it. Zero port with empty data closes it.
struct PreviewRecord {
    let stream: UInt32
    let port: UInt16
    let data: Data

    var encoded: Data {
        var bytes = Data()
        withUnsafeBytes(of: stream.bigEndian) { bytes.append(contentsOf: $0) }
        withUnsafeBytes(of: port.bigEndian) { bytes.append(contentsOf: $0) }
        withUnsafeBytes(of: UInt32(data.count).bigEndian) { bytes.append(contentsOf: $0) }
        bytes.append(data)
        return bytes
    }

    static func decode(_ batch: Data) throws -> [Self] {
        var bytes = batch[...]
        var parts: [Self] = []
        while !bytes.isEmpty {
            guard bytes.count >= 10 else { throw URLError(.cannotDecodeRawData) }
            let stream = bytes.prefix(4).reduce(UInt32(0)) { $0 << 8 | UInt32($1) }
            let port = bytes.dropFirst(4).prefix(2).reduce(UInt16(0)) { $0 << 8 | UInt16($1) }
            let size = bytes.dropFirst(6).prefix(4).reduce(0) { $0 << 8 | Int($1) }
            bytes = bytes.dropFirst(10)
            guard stream > 0, bytes.count >= size else { throw URLError(.cannotDecodeRawData) }
            parts.append(Self(stream: stream, port: port, data: Data(bytes.prefix(size))))
            bytes = bytes.dropFirst(size)
        }
        return parts
    }
}
