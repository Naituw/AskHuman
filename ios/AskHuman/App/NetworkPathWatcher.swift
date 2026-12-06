import Foundation
import Network
import AHCore

/// Observes system network path transitions (`NWPathMonitor`) on a background queue and notifies
/// `PhoneEngine` so reconnect backoff wakes immediately and switched interfaces probe dead sockets.
final class NetworkPathWatcher: @unchecked Sendable {
    private let monitor = NWPathMonitor()
    private let queue = DispatchQueue(label: "com.askhuman.network-path", qos: .utility)
    private let backend: RemoteBackend

    init(backend: RemoteBackend) {
        self.backend = backend
    }

    func start() {
        monitor.pathUpdateHandler = { [backend] path in
            let satisfied = path.status == .satisfied
            let fingerprint = Self.fingerprint(for: path)
            Task {
                await backend.handleNetworkPathChanged(satisfied: satisfied, interfaceFingerprint: fingerprint)
            }
        }
        monitor.start(queue: queue)
    }

    deinit {
        monitor.cancel()
    }

    private static func fingerprint(for path: NWPath) -> String {
        var kinds: [String] = []
        if path.usesInterfaceType(.wifi) { kinds.append("wifi") }
        if path.usesInterfaceType(.cellular) { kinds.append("cell") }
        if path.usesInterfaceType(.wiredEthernet) { kinds.append("eth") }
        if path.usesInterfaceType(.other) { kinds.append("other") }
        let ip = "\(path.supportsIPv4 ? 4 : 0)-\(path.supportsIPv6 ? 6 : 0)-\(path.isExpensive ? 1 : 0)-\(path.isConstrained ? 1 : 0)"
        return kinds.joined(separator: ",") + "|" + ip
    }
}
