import Foundation
import AHProtocol
import AHStore
import AHTransport

/// Everything of one pairing attempt (plan §3.3). The phone derives the same keys and check code
/// as the Mac from the pairing code and its own ephemeral key.
struct PairingFlow {
    let id = UUID()
    var code: PairCode
    var relayUrl: String { PushRegistration.normalizedRelayURL(code.r) }
    var settings: BrokerSettings?
    var direct: DirectEndpoint?
    var directSocket: DirectSocket?
    var writingPairDone = false
    var failedTargets: [DirectDialTarget] = []
    var isDirect: Bool { direct != nil }
    let keyPair: AHCrypto.KeyPair
    let ticketKey: Data
    let keys: AHCrypto.PairKeys
    let sas: String
    var stage: PairingStage
    var requestSent = false
    let expiresAt: Date
    let pairTopic: String

    var macId: String { code.m }
}

extension PhoneEngine {
    // MARK: state

    func pairingState() -> PairingState? {
        guard let flow = pairingFlow else { return terminalPairing }
        return PairingState(stage: flow.stage, macName: flow.code.mn, sas: flow.sas, expiresAt: flow.expiresAt, canCancel: !flow.writingPairDone)
    }

    // MARK: start

    public func startPairing(code text: String) async {
        guard pairingFlow?.writingPairDone != true else { return }
        terminalPairing = nil
        guard let code = PairCode.decode(text), code.v == Wire.proto, Bytes.isValidId(code.m), Bytes.isValidId(code.t),
              let secret = Bytes.b64uDecode(code.ts), secret.count == 32,
              let macPublic = Bytes.b64uDecode(code.ek), macPublic.count == 32
        else {
            return failImmediately(.invalidCode, macName: "")
        }
        let now = clock.now()
        let expiresAt = Date(timeIntervalSince1970: TimeInterval(code.x))
        guard expiresAt > now else { return failImmediately(.expired, macName: code.mn) }

        var effective: BrokerSettings?
        var direct: DirectEndpoint?
        if code.isDirect {
            guard code.u == Wire.directUser, let port = code.dp, port != 0 else {
                return failImmediately(.invalidCode, macName: code.mn)
            }
            direct = DirectEndpoint(port: port, fixedHost: code.df, hosts: code.dh ?? [], relayUrl: code.r)
        } else {
            guard Wire.isValidBrokerUser(code.u), !code.h.isEmpty else { return failImmediately(.invalidCode, macName: code.mn) }
            var incoming = BrokerSettings(code: code)
            if let current = settings, hasBrokerMac, !current.sameAccount(as: incoming) {
                return failImmediately(.differentBroker, macName: code.mn)
            }
            if let current = settings, current.sameAccount(as: incoming) { incoming.lastTransport = current.lastTransport }
            effective = incoming
        }

        let keyPair = AHCrypto.KeyPair()
        guard let shared = keyPair.sharedSecret(with: macPublic) else { return failImmediately(.invalidCode, macName: code.mn) }
        let phoneId = vault.phoneId()
        let keys = AHCrypto.derivePairKeys(
            sharedSecret: shared,
            context: AHCrypto.PairContext(
                macId: code.m, phoneId: phoneId, ticketId: code.t, ticketSecret: secret, macPublic: macPublic,
                phonePublic: keyPair.publicKey
            )
        )
        let flow = PairingFlow(
            code: code, settings: effective, direct: direct, keyPair: keyPair, ticketKey: AHCrypto.ticketKey(ticketSecret: secret, ticketId: code.t),
            keys: keys, sas: AHCrypto.sasCode(kSas: keys.sas), stage: .connecting, expiresAt: expiresAt,
            pairTopic: Wire.topicPair(user: code.u, ticketId: code.t)
        )

        let differentAccount: Bool = {
            guard let active = activeSettings, let effective else { return false }
            return !active.sameAccount(as: effective) || active.password != effective.password
        }()
        if pairingFlow != nil { await cancelPairing() }
        pairingFlow = flow
        foreground = true
        let remaining = expiresAt.timeIntervalSince(now)
        after("pairing", remaining) { engine in await engine.pairingExpired() }

        startDirectPeers()
        if flow.isDirect {
            dialPairing()
        } else if case .connected = phase, !differentAccount {
            // Already on the right broker account: just listen on the ticket topic.
            pendingSubscriptions.insert(flow.pairTopic)
            broker.subscribe([flow.pairTopic])
        } else {
            disconnectBroker()
            resetConnectionState()
            phase = .idle
            startConnecting()
        }
        publish()
    }

    func failImmediately(_ failure: PairingFailure, macName: String) {
        terminalPairing = PairingState(stage: .failed(failure), macName: macName, sas: nil, expiresAt: clock.now())
        publish()
    }

    func pairingExpired() {
        guard let flow = pairingFlow else { return }
        if case .finishing = flow.stage { return }
        failPairing(.expired)
        publish()
    }

    // MARK: protocol

    func dialPairing() {
        pairingFlow?.failedTargets = []
        guard let flow = pairingFlow, let direct = flow.direct, !flow.requestSent else { return }
        pairingTask?.cancel()
        pairingTask = Task {
            while !Task.isCancelled, let failed = pairingFlow?.failedTargets {
                let targets = direct.targets(service: discovered[flow.macId]).filter { !failed.contains($0) }
                // Bonjour can supply a new endpoint until the ticket expires.
                guard !targets.isEmpty, let (socket, target) = await dialDirect(targets) else { return }
                guard !Task.isCancelled else { socket.close(); return }
                pairingFlow?.directSocket = socket
                after("pair.auth", Self.directAuthTimeout) { engine in await engine.pairAuthTimedOut(socket) }
                await sendPairRequest()
                let down = Wire.topicDown(user: Wire.directUser, phoneId: vault.phoneId())
                while let frame = try? await socket.receive() {
                    guard pairingFlow?.directSocket === socket else { return }
                    if await onPairAcceptCandidate(topic: down, payload: frame) { return }
                    await onPairTopic(payload: frame)
                    guard pairingFlow?.directSocket === socket else { return }
                    publish()
                }
                guard pairingFlow?.directSocket === socket else { return }
                cancelTimer("pair.auth")
                socket.close()
                if pairingFlow?.stage == .macConfirming { return failPairing(.failed(String(localized: "Could not reach the computer."))) }
                pairingFlow?.failedTargets.append(target)
                pairingFlow?.directSocket = nil
                pairingFlow?.requestSent = false
                pairingFlow?.stage = .connecting
                publish()
            }
        }
    }

    private func pairAuthTimedOut(_ socket: DirectSocket) {
        if pairingFlow?.directSocket === socket, pairingFlow?.stage == .waitingForMac { socket.close() }
    }

    func sendPairRequest() async {
        guard var flow = pairingFlow, !flow.requestSent else { return }
        flow.requestSent = true
        flow.stage = .waitingForMac
        pairingFlow = flow
        let request = PairRequest(
            phoneId: vault.phoneId(), name: config.deviceName, ek: Bytes.b64u(flow.keyPair.publicKey),
            appVer: config.appVersion
        )
        guard let plain = try? Plain(request, nowMs: clock.nowMs()),
              let bytes = try? plain.sealed(key: flow.ticketKey, scope: .topic(flow.pairTopic), sender: vault.phoneId(), kid: Wire.kidTicket)
        else {
            return failPairing(.failed("Could not build the pairing request."))
        }
        if let socket = flow.directSocket {
            publish()
            do { try await socket.send(bytes, priority: .high) }
            catch { socket.close() }
            return
        }
        let sent = await publishPayload(topic: flow.pairTopic, payload: bytes, retain: false)
        if !sent, pairingFlow?.id == flow.id { failPairing(.failed("Could not reach the broker.")) }
    }

    /// A message on the ticket topic: `pair.pending` or `pair.reject`, sealed with the ticket key.
    func onPairTopic(payload: Data) async {
        guard let flow = pairingFlow, let env = try? AHEnvelope.parseFrame(payload), env.sender == flow.macId, env.kid == Wire.kidTicket,
              case let .message(plain) = try? AHEnvelope.openMessage(key: flow.ticketKey, scope: .topic(flow.pairTopic), frame: env),
              abs(plain.ts - clock.nowMs()) <= Wire.clockSkewMs
        else { return }
        switch plain.t {
        case Wire.T.pairPending:
            if case .waitingForMac = flow.stage {
                cancelTimer("pair.auth")
                pairingFlow?.failedTargets = []
                pairingFlow?.stage = .macConfirming
            }
        case Wire.T.pairReject:
            let reason = (try? plain.body(as: PairReject.self).reason) ?? "rejected"
            failPairing(.rejected(reason))
        default:
            break
        }
    }

    /// Tries a message on the phone's own topic as the pairing's `pair.accept` (keys not stored
    /// yet). Returns `true` when the message was consumed by the pairing.
    func onPairAcceptCandidate(topic: String, payload: Data) async -> Bool {
        guard let flow = pairingFlow, let env = try? AHEnvelope.parseFrame(payload), env.sender == flow.macId, env.kid == Wire.kidPair,
              case let .message(plain) = try? AHEnvelope.openMessage(key: flow.keys.m2p, scope: .topic(topic), frame: env),
              plain.t == Wire.T.pairAccept, abs(plain.ts - clock.nowMs()) <= Wire.clockSkewMs,
              let accept = try? plain.body(as: PairAccept.self), accept.macId == flow.macId
        else { return false }
        await completePairing(flow: flow, accept: accept)
        return true
    }

    private func migrateBrokerRelays(replacing macId: String) throws {
        guard let settings else { return }
        for (id, mac) in macs where id != macId && mac.record.direct == nil && mac.record.relayUrl == nil {
            var record = mac.record
            record.relayUrl = settings.relayUrl
            try vault.savePairing(record)
            macs[id]?.record = record
        }
    }

    func completePairing(flow: PairingFlow, accept: PairAccept) async {
        pairingFlow?.stage = .finishing
        cancelTimer("pair.auth")
        publish()
        await registerPushIfNeeded(for: flow.relayUrl)
        guard pairingFlow?.id == flow.id else { return }

        let phoneId = vault.phoneId()
        let topic = Wire.topicUp(user: flow.code.u, macId: flow.macId)
        let registration = vault.pushRegistration(forRelay: flow.relayUrl)
        let done = PairDone(name: config.deviceName, handle: registration?.handle, env: registration?.env,
                            expiresAt: registration?.expiresAt)
        let bytes: Data
        do {
            bytes = try Plain(done, nowMs: clock.nowMs()).sealed(
                key: flow.keys.p2m, scope: .topic(topic), sender: phoneId, kid: Wire.kidPair
            )
            if !flow.isDirect {
                let delay = bucket.take(now: clock.now().timeIntervalSince1970)
                if delay > 0 { try await clock.sleep(seconds: delay) }
            }
        } catch { return failPairing(.failed("Could not build the pairing confirmation.")) }
        guard pairingFlow?.id == flow.id else { return }

        // PairDone activates these keys on the Mac. Keep the old runtime until delivery succeeds.
        let previousRecord = macs[flow.macId]?.record
        var record = PairingRecord(
            macId: flow.macId, macName: accept.macName.isEmpty ? flow.code.mn : accept.macName, alias: previousRecord?.alias,
            macIcon: DeviceIcon(wireValue: accept.macIcon)?.rawValue ?? previousRecord?.macIcon,
            iconOverride: previousRecord?.iconOverride,
            phoneId: phoneId, kid: Wire.kidPair, m2p: flow.keys.m2p, p2m: flow.keys.p2m, pairedAt: clock.now(),
            caps: accept.caps, direct: flow.direct, relayUrl: flow.isDirect ? nil : flow.code.r
        )
        do {
            if !flow.isDirect { try migrateBrokerRelays(replacing: flow.macId) }
            try vault.savePairing(record)
        } catch {
            return failPairing(.failed("Could not store the pairing keys."))
        }

        pairingFlow?.writingPairDone = true
        publish()
        let sent: Bool
        if let socket = flow.directSocket {
            do {
                try await socket.send(bytes, priority: .high)
                sent = true
            } catch { sent = false }
        } else {
            sent = await publishPayload(topic: topic, payload: bytes, retain: false)
        }
        pairingFlow?.writingPairDone = false
        guard sent else {
            if let previousRecord {
                do { try vault.savePairing(macs[flow.macId]?.record ?? previousRecord) }
                catch {
                    failPairing(.failed("Could not restore the previous pairing keys."))
                    resumePairDoneWaiters()
                    return
                }
            } else {
                vault.removePairing(macId: flow.macId)
            }
            failPairing(.failed(String(localized: "Could not reach the computer to finish the pairing.")))
            resumePairDoneWaiters()
            return
        }
        if let current = macs[flow.macId]?.record {
            if current.alias != record.alias || current.iconOverride != record.iconOverride {
                record.alias = current.alias
                record.iconOverride = current.iconOverride
                try? vault.savePairing(record)
            }
            stopDirectPeer(flow.macId)
            resetPeer(flow.macId)
        }
        var runtime = MacRuntime(record: record, lastSeenAt: clock.now())
        runtime.caps = accept.caps
        if !flow.isDirect { runtime.presence = presenceCache[flow.macId] }
        macs[flow.macId] = runtime
        if let brokerSettings = flow.settings {
            settings = brokerSettings
            vault.broker = brokerSettings
        }
        pushSent[flow.macId] = registration?.handle
        cancelTimer("pairing")
        if !flow.isDirect { broker.unsubscribe([flow.pairTopic]) }
        pairingTask = nil
        pairingFlow = nil
        refreshPushStatus()
        if !pairDoneWaiters.isEmpty {
            flow.directSocket?.close()
            resumePairDoneWaiters()
            return
        }
        reconcileBrokerConnection()
        updateDirectBrowser()
        terminalPairing = PairingState(stage: .done(macId: flow.macId), macName: record.macName, sas: flow.sas, expiresAt: flow.expiresAt)
        emit(.pairingFinished(macId: flow.macId))
        if let socket = flow.directSocket {
            if wantsDirectPeer(flow.macId) {
                await installDirect(flow.macId, socket)
            } else {
                socket.close()
                publish()
            }
        } else {
            publish()
            await evaluateHello(flow.macId)
        }
        if let token = deviceToken, !flow.relayUrl.isEmpty, macs[flow.macId] != nil,
           vault.pushRegistration(forRelay: flow.relayUrl)?.tokenDigest != tokenDigest(token) {
            await registerPushIfNeeded(for: flow.relayUrl)
            if macs[flow.macId]?.sync.isHandshaken == true { await sendPushHandle(to: flow.macId) }
            publish()
        }
    }

    private func resumePairDoneWaiters() {
        let waiters = pairDoneWaiters
        pairDoneWaiters.removeAll()
        for waiter in waiters { waiter.resume() }
    }

    func failPairing(_ failure: PairingFailure) {
        guard let flow = pairingFlow else { return }
        endPairing(flow)
        terminalPairing = PairingState(stage: .failed(failure), macName: flow.code.mn, sas: flow.sas, expiresAt: flow.expiresAt)
        publish()
    }

    private func endPairing(_ flow: PairingFlow) {
        cancelTimer("pairing")
        cancelTimer("pair.auth")
        pairingTask?.cancel()
        pairingTask = nil
        flow.directSocket?.close()
        if !flow.isDirect, case .connected = phase { broker.unsubscribe([flow.pairTopic]) }
        pairingFlow = nil
        refreshPushStatus()
        reconcileBrokerConnection()
        updateDirectBrowser()
        wakeDirect(flow.macId)
    }

    public func cancelPairing() async {
        guard let flow = pairingFlow, !flow.writingPairDone else { return }
        endPairing(flow)
        terminalPairing = nil
        publish()
    }

    public func finishPairing() async {
        terminalPairing = nil
        publish()
    }
}
