import Foundation
import CryptoKit
import AHProtocol
import AHStore

// Push registration (plan §7): each relay issues its own handle, shared only by Macs using that relay.

extension PhoneEngine {
    /// Renew the handle when less than this is left of its lifetime.
    static let handleRenewWindow: TimeInterval = 30 * 24 * 3600

    func relayUrl(for macId: String) -> String {
        guard let record = macs[macId]?.record else { return "" }
        let url = record.direct?.relayUrl ?? record.relayUrl ?? settings?.relayUrl ?? ""
        return PushRegistration.normalizedRelayURL(url)
    }

    public func updatePushToken(_ token: Data?) async {
        deviceToken = token
        relayPushStatuses = [:]
        if token == nil {
            refreshPushStatus()
        } else {
            var urls = Set(macs.keys.map { relayUrl(for: $0) })
            urls.remove("")
            refreshPushStatus()
            for url in urls.sorted() { await registerPushIfNeeded(for: url) }
            // Registering takes a network round trip: the session may have moved on (or ended) meanwhile.
            // A Mac that answered `hello` takes the handle even before its snapshots arrive, and one that
            // did not yet gets it with its next handshake (`onHelloAck`).
            for id in macs.keys.sorted() where macs[id]?.sync.isHandshaken == true { await sendPushHandle(to: id) }
        }
        publish()
    }

    func tokenDigest(_ token: Data) -> String {
        SHA256.hash(data: token).map { String(format: "%02x", $0) }.joined()
    }

    func refreshPushStatus() {
        guard let token = deviceToken else {
            pushStatus = .noToken
            return
        }
        var urls = Set(macs.keys.map { relayUrl(for: $0) })
        if let flow = pairingFlow, flow.stage == .finishing { urls.insert(flow.relayUrl) }
        urls.remove("")
        relayPushStatuses = relayPushStatuses.filter { urls.contains($0.key) }
        guard !urls.isEmpty else {
            pushStatus = .noRelay
            return
        }
        let digest = tokenDigest(token)
        let now = clock.now()
        var earliestExpiry: Date?
        var registering = false
        for url in urls.sorted() {
            switch relayPushStatuses[url] {
            case .failed(let message):
                pushStatus = .failed(message)
                return
            case .registering:
                registering = true
            case .registered(let exp):
                earliestExpiry = earliestExpiry.map { min($0, exp) } ?? exp
            case .noToken, .noRelay, nil:
                if let current = vault.pushRegistration(forRelay: url), current.tokenDigest == digest, current.env == config.pushEnv,
                   Date(timeIntervalSince1970: TimeInterval(current.expiresAt)).timeIntervalSince(now) > Self.handleRenewWindow {
                    let exp = Date(timeIntervalSince1970: TimeInterval(current.expiresAt))
                    earliestExpiry = earliestExpiry.map { min($0, exp) } ?? exp
                } else {
                    registering = true
                }
            }
        }
        if registering {
            pushStatus = .registering
        } else if let earliestExpiry {
            pushStatus = .registered(expiresAt: earliestExpiry)
        } else {
            pushStatus = .noRelay
        }
    }

    func registerPushIfNeeded(for relayUrl: String, force: Bool = false) async {
        let url = PushRegistration.normalizedRelayURL(relayUrl)
        guard let token = deviceToken, !url.isEmpty else {
            refreshPushStatus()
            return
        }
        let epoch = pushEpoch
        let digest = tokenDigest(token)
        let now = clock.now()
        if !force, let current = vault.pushRegistration(forRelay: url), current.tokenDigest == digest, current.env == config.pushEnv,
           Date(timeIntervalSince1970: TimeInterval(current.expiresAt)).timeIntervalSince(now) > Self.handleRenewWindow {
            relayPushStatuses[url] = .registered(expiresAt: Date(timeIntervalSince1970: TimeInterval(current.expiresAt)))
            refreshPushStatus()
            return
        }
        relayPushStatuses[url] = .registering
        refreshPushStatus()
        publish()
        do {
            let handle = try await relay.register(relayUrl: url, deviceToken: token, env: config.pushEnv, bundleId: config.bundleId)
            guard deviceToken == token, pushEpoch == epoch, !Task.isCancelled else { return }
            let registration = PushRegistration(handle: handle.handle, env: config.pushEnv, expiresAt: handle.expiresAt, tokenDigest: digest)
            vault.setPushRegistration(registration, forRelay: url)
            relayPushStatuses[url] = .registered(expiresAt: Date(timeIntervalSince1970: TimeInterval(handle.expiresAt)))
            for id in macs.keys where self.relayUrl(for: id) == url { pushSent[id] = nil }
            refreshPushStatus()
        } catch {
            guard deviceToken == token, pushEpoch == epoch, !Task.isCancelled else { return }
            relayPushStatuses[url] = .failed((error as? LocalizedError)?.errorDescription ?? "\(error)")
            refreshPushStatus()
        }
    }

    /// Gives a Mac the current handle (once per handle and session). Only a message that went out counts
    /// as sent: the link can be going down while this runs, and a handle the Mac never got means no push
    /// ever reaches this phone (the Mac does not ask for it).
    func sendPushHandle(to macId: String) async {
        guard let registration = vault.pushRegistration(forRelay: relayUrl(for: macId)), pushSent[macId] != registration.handle else { return }
        pushSent[macId] = registration.handle
        let sent = await send(PushRegister(handle: registration.handle, env: registration.env, expiresAt: registration.expiresAt), to: macId)
        if !sent, pushSent[macId] == registration.handle { pushSent[macId] = nil }
    }

    func onPushState(_ macId: String, _ state: PushState) {
        macs[macId]?.pushStatus = state.status
        guard state.status == "gone" || state.status == "missing" else { return }
        // The relay or the Mac lost the handle: renew and resend.
        pushSent[macId] = nil
        Task {
            await self.registerPushIfNeeded(for: relayUrl(for: macId), force: state.status == "gone")
            await self.sendPushHandle(to: macId)
            self.publish()
        }
    }

}
