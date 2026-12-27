import AHStore
import Foundation
import Network

protocol DirectEndpointBrowsing: Sendable {
    func results() -> AsyncStream<[String: NWEndpoint]>
}

struct DirectBrowser: DirectEndpointBrowsing {
    func results() -> AsyncStream<[String: NWEndpoint]> {
        AsyncStream { output in
            let browser = NWBrowser(for: .bonjourWithTXTRecord(type: "_askhuman._tcp", domain: nil), using: .tcp)
            browser.browseResultsChangedHandler = { results, _ in
                var endpoints: [String: NWEndpoint] = [:]
                for result in results {
                    guard case .service = result.endpoint, case .bonjour(let txt) = result.metadata,
                          let id = txt.dictionary["id"] else { continue }
                    endpoints[id] = result.endpoint
                }
                output.yield(endpoints)
            }
            output.onTermination = { _ in browser.cancel() }
            browser.start(queue: .global())
        }
    }
}

enum DirectDialTarget: Sendable, Equatable {
    case bonjour(NWEndpoint)
    case fixedHost(String, UInt16)
    case host(String, UInt16)

    private static func validFixedIPv4(_ bytes: Data, allowLoopback: Bool) -> Bool {
        let first = bytes[0]
        return bytes.contains { $0 != 0 } && !(224...239).contains(first) && (allowLoopback || first != 127)
    }

    private static func validDNSName(_ host: String) -> Bool {
        let name = host.dropLast(host.hasSuffix(".") ? 1 : 0)
        guard name.utf8.count <= 253, name.contains(where: { $0.isASCII && $0.isLetter }) else { return false }
        return name.split(separator: ".", omittingEmptySubsequences: false).allSatisfy { label in
            (1...63).contains(label.utf8.count) && label.first != "-" && label.last != "-" &&
                label.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") }
        }
    }

    func endpoint(allowLoopback: Bool) -> NWEndpoint? {
        switch self {
        case .bonjour(let endpoint):
            return endpoint
        case .fixedHost(let host, let port), .host(let host, let port):
            guard port != 0, let port = NWEndpoint.Port(rawValue: port) else { return nil }
            let address = NWEndpoint.Host(host)
            if case .fixedHost = self {
                switch address {
                case .ipv4(let ip):
                    // Network maps IPv4-mapped IPv6 to this case and also accepts abbreviated IPv4.
                    guard host.contains(":") || host == ip.rawValue.map(String.init).joined(separator: "."),
                          Self.validFixedIPv4(ip.rawValue, allowLoopback: allowLoopback) else { return nil }
                case .ipv6(let ip):
                    let bytes = ip.rawValue
                    if bytes.prefix(10).allSatisfy({ $0 == 0 }), bytes[10] == 0xff, bytes[11] == 0xff {
                        guard Self.validFixedIPv4(Data(bytes.suffix(4)), allowLoopback: allowLoopback) else { return nil }
                    } else {
                        guard bytes.contains(where: { $0 != 0 }), bytes[0] != 0xff,
                              allowLoopback || ip != .loopback else { return nil }
                    }
                case .name:
                    guard Self.validDNSName(host) else { return nil }
                @unknown default: return nil
                }
            } else if !DirectSocket.isAllowedDirectHost(host, allowLoopback: allowLoopback) {
                return nil
            }
            return .hostPort(host: address, port: port)
        }
    }
}

extension DirectEndpoint {
    func targets(service: NWEndpoint?) -> [DirectDialTarget] {
        var targets: [DirectDialTarget] = []
        if let service { targets.append(.bonjour(service)) }
        if let fixedHost { targets.append(.fixedHost(fixedHost, port)) }
        return targets + hosts.map { .host($0, port) }
    }
}
