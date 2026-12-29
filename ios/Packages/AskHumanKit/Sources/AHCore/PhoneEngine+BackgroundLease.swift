import Foundation
import AHProtocol

// Ref-counted background leases unify background drag-and-drop asset exports and headless
// AppIntent commands so both broker and direct peers connect with `fg: 0` (never suppressing
// APNs pushes) and disconnect cleanly once the final lease ends while still backgrounded.

struct BackgroundLease: Equatable, Sendable {
    enum Kind: Equatable, Sendable {
        case assetExport
        case command
    }

    enum Scope: Equatable, Sendable {
        case mac(String)
        case macs(Set<String>)
        case all
    }

    var kind: Kind
    var scope: Scope
}

extension PhoneEngine {
    var hasBackgroundLeases: Bool { !backgroundLeases.isEmpty }

    var hasAssetExportLeases: Bool {
        backgroundLeases.values.contains { $0.kind == .assetExport }
    }

    var exportingMacIds: Set<String> {
        var ids: Set<String> = []
        for lease in backgroundLeases.values where lease.kind == .assetExport {
            switch lease.scope {
            case .mac(let id): ids.insert(id)
            case .macs(let set): ids.formUnion(set)
            case .all: ids.formUnion(macs.keys)
            }
        }
        return ids
    }

    /// Paired Mac IDs currently covered by at least one active background lease.
    var leasedMacIds: Set<String> {
        var result: Set<String> = []
        let paired = Set(macs.keys)
        for lease in backgroundLeases.values {
            switch lease.scope {
            case .all:
                return paired
            case .mac(let id):
                if paired.contains(id) { result.insert(id) }
            case .macs(let ids):
                result.formUnion(ids.intersection(paired))
            }
        }
        return result
    }

    public func currentState() async -> EngineState {
        snapshot()
    }

    public func acquireBackgroundLease(macIds: Set<String>?) async -> UUID {
        let token = UUID()
        let scope: BackgroundLease.Scope = macIds.map(BackgroundLease.Scope.macs) ?? .all
        backgroundLeases[token] = BackgroundLease(kind: .command, scope: scope)
        if !foreground && !departing {
            startDirectPeers()
            startConnecting()
            if subscribed {
                await publishBackgroundPresence()
            }
        }
        publish()
        return token
    }

    public func waitForReadiness(
        macIds: Set<String>?, readiness: BackgroundReadiness, timeout: TimeInterval
    ) async -> BackgroundLeaseSnapshot {
        let targets: Set<String>
        if let macIds {
            targets = macIds.intersection(macs.keys)
        } else {
            targets = Set(macs.keys)
        }
        guard !targets.isEmpty else {
            return BackgroundLeaseSnapshot(state: snapshot(), readyMacIds: [], unreachableMacIds: [], timedOut: false)
        }
        let deadline = clock.now().addingTimeInterval(max(0.1, timeout))
        while true {
            if Task.isCancelled { break }
            if !departing {
                if !foreground && hasBackgroundLeases {
                    // Kick only unstarted/idle transports (e.g. after `goodbye()` clears `departing`);
                    // never reset `.backoff` or `.refused` inside the wait loop.
                    startIdleDirectPeersForBackgroundLease()
                    if phase == .idle {
                        startConnecting()
                    }
                    if subscribed && !backgroundPresencePublished {
                        await publishBackgroundPresence()
                    }
                }
                let ready = Set(targets.filter { isMacReady($0, for: readiness) })
                let settledUnreachable = Set(targets.filter { !ready.contains($0) && isMacDefinitelyUnreachable($0) })
                if ready.count + settledUnreachable.count == targets.count {
                    return BackgroundLeaseSnapshot(
                        state: snapshot(), readyMacIds: ready, unreachableMacIds: settledUnreachable, timedOut: false
                    )
                }
            }
            if clock.now() >= deadline { break }
            do {
                try await clock.sleep(seconds: 0.05)
            } catch {
                break
            }
        }
        let ready = Set(targets.filter { isMacReady($0, for: readiness) })
        let unreachable = targets.subtracting(ready)
        return BackgroundLeaseSnapshot(
            state: snapshot(), readyMacIds: ready, unreachableMacIds: unreachable, timedOut: !unreachable.isEmpty
        )
    }

    public func releaseBackgroundLease(_ token: UUID) async {
        await finishBackgroundLease(token)
    }

    func finishBackgroundLease(_ token: UUID) async {
        guard backgroundLeases.removeValue(forKey: token) != nil else { return }
        if !foreground, backgroundLeases.isEmpty, !departing {
            await goodbye()
            if foreground || hasBackgroundLeases {
                startDirectPeers()
                startConnecting()
            }
        } else if !foreground, !departing {
            await reconcileBackgroundLeases()
        }
    }

    func reconcileBackgroundLeases(enteringBackground: Bool = false) async {
        guard !foreground else { return }
        let leased = leasedMacIds
        for id in macs.keys where isDirectMac(id) && !leased.contains(id) && directPeerState[id] != .idle {
            stopDirectPeer(id)
            resetPeer(id)
            directPeerState[id] = .idle
        }
        updateDirectBrowser()
        if enteringBackground {
            for id in leased where isDirectMac(id) && directSockets[id] != nil {
                await sendHello(id, attempt: 1)
            }
        }
        guard !foreground else { return }
        if wantsBrokerConnection() {
            await publishBackgroundPresence()
        } else {
            await publishOfflinePresence()
            if wantsBrokerConnection() {
                foregroundPublished = false
                backgroundPresencePublished = false
                if foreground {
                    await ensureForegroundPresence()
                } else {
                    await publishBackgroundPresence()
                }
            } else {
                reconcileBrokerConnection()
            }
        }
        publish()
    }

    private func startIdleDirectPeersForBackgroundLease() {
        updateDirectBrowser()
        for id in leasedMacIds where isDirectMac(id) {
            if directPeerState[id] == nil || directPeerState[id] == .idle {
                connectPeer(id, resetBackoff: false)
            }
        }
    }

    func publishBackgroundPresence() async {
        guard !foreground, wantsBrokerConnection(), subscribed, !backgroundPresencePublished, !publishingBackgroundPresence,
              let active = activeSettings
        else { return }
        let attempt = connectAttempt
        let presence = Presence(o: 1, t: clock.nowMs() / 1000, r: "phone", fg: 0)
        guard let payload = try? AHJSON.encoder.encode(presence) else { return }
        publishingBackgroundPresence = true
        let sent = await publishPayload(
            topic: Wire.topicPresence(user: active.username, deviceId: vault.phoneId()), payload: payload, retain: true
        )
        if connectAttempt == attempt {
            publishingBackgroundPresence = false
            if sent, !foreground, subscribed {
                backgroundPresencePublished = true
            }
        }
        // Foreground may have returned while the publication was in flight.
        if foreground {
            foregroundPublished = false
            await ensureForegroundPresence()
        }
    }

    private func isMacReady(_ id: String, for readiness: BackgroundReadiness) -> Bool {
        guard let mac = macs[id], mac.sync == .synced else { return false }
        if readiness.contains(.agents), mac.agentsRev == nil { return false }
        if readiness.contains(.away) {
            let caps = mac.caps ?? mac.record.caps
            if caps.away && mac.awayRev == nil { return false }
        }
        return true
    }

    private func isMacDefinitelyUnreachable(_ id: String) -> Bool {
        guard let mac = macs[id] else { return true }
        if isDirectMac(id) {
            if case .backoff = directPeerState[id] { return true }
            return false
        }
        guard activeSettings != nil else { return true }
        switch phase {
        case .refused:
            return true
        case .connected:
            if mac.presence != nil && !mac.online { return true }
            if presenceSettled && !mac.online { return true }
            return false
        case .idle, .connecting, .backoff:
            return false
        }
    }
}
