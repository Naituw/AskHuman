import AHProtocol
import AHTransport
import Foundation
import Network

enum DirectPeerPhase: Equatable {
    case idle, connecting, connected, backoff(retryAt: Date)
}

extension PhoneEngine {
    func isDirectMac(_ id: String) -> Bool { macs[id]?.record.direct != nil }

    func topicUser(for id: String) -> String? {
        isDirectMac(id) ? Wire.directUser : activeSettings?.username
    }

    func isTransportReady(for id: String) -> Bool {
        if isDirectMac(id) { return directSockets[id] != nil }
        if case .connected = phase { return true }
        return false
    }

    static let directAuthTimeout: TimeInterval = 3

    func wantsDirectPeer(_ id: String) -> Bool {
        isDirectMac(id) && (foreground || exportingMacIds.contains(id))
    }

    func updateDirectBrowser() {
        guard (foreground && pairingFlow?.isDirect == true) || macs.keys.contains(where: wantsDirectPeer) else {
            browserTask?.cancel()
            browserTask = nil
            discovered.removeAll()
            return
        }
        guard browserTask == nil else { return }
        let results = directBrowser.results()
        browserTask = Task { [weak self] in
            for await endpoints in results {
                await self?.discoveredEndpoints(endpoints)
            }
        }
    }

    private func discoveredEndpoints(_ endpoints: [String: NWEndpoint]) {
        guard !Task.isCancelled else { return }
        let previous = discovered
        discovered = endpoints
        for (id, endpoint) in endpoints where previous[id] != endpoint {
            if pairingFlow?.macId == id, pairingFlow?.isDirect == true {
                dialPairing()
            } else {
                if remainingTargets[id] != nil, let direct = macs[id]?.record.direct {
                    remainingTargets[id] = direct.targets(service: endpoint)
                }
                directConnectTasks.removeValue(forKey: id)?.cancel()
                wakeDirect(id)
            }
        }
    }

    func startDirectPeers() {
        updateDirectBrowser()
        for id in macs.keys where isDirectMac(id) { wakeDirect(id) }
    }

    func wakeDirect(_ id: String) {
        connectPeer(id, resetBackoff: true)
    }

    func connectPeer(_ id: String, resetBackoff: Bool = false, remaining: [DirectDialTarget]? = nil) {
        guard directConnectTasks[id] == nil, directSockets[id] == nil,
              wantsDirectPeer(id), let direct = macs[id]?.record.direct,
              pairingFlow?.macId != id else { return }
        if resetBackoff { directBackoff[id] = nil }
        cancelTimer("peer." + id)
        directPeerState[id] = .connecting
        let targets = remaining ?? direct.targets(service: discovered[id])
        directConnectTasks[id] = Task {
            let result = await dialDirect(targets)
            guard !Task.isCancelled else { result?.socket.close(); return }
            directConnectTasks[id] = nil
            guard let (socket, target) = result else { return scheduleDirectRetry(id) }
            remainingTargets[id] = targets.filter { $0 != target }
            after("peer.auth." + id, Self.directAuthTimeout) { engine in
                await engine.authenticationTimedOut(id, socket)
            }
            await installDirect(id, socket)
        }
        publish()
    }

    private func authenticationTimedOut(_ id: String, _ socket: DirectSocket) {
        if remainingTargets[id] != nil { onUnexpectedDirectLoss(id, socket: socket) }
    }

    func installDirect(_ id: String, _ socket: DirectSocket) async {
        directSockets[id] = socket
        directPeerState[id] = .connected
        publish()
        Task { await readDirect(id, socket: socket) }
        await sendHello(id, attempt: 1)
    }

    func scheduleDirectRetry(_ id: String) {
        let delay = directBackoff[id, default: ReconnectBackoff()].next()
        directPeerState[id] = .backoff(retryAt: clock.now().addingTimeInterval(delay))
        after("peer." + id, delay) { engine in await engine.connectPeer(id) }
        publish()
    }

    func stopDirectPeer(_ id: String) {
        cancelTimer("peer." + id)
        cancelTimer("peer.auth." + id)
        remainingTargets[id] = nil
        directConnectTasks.removeValue(forKey: id)?.cancel()
        directBackoff[id] = nil
        directPeerState[id] = nil
    }
}
