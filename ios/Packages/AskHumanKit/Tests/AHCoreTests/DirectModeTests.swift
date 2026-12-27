import CryptoKit
import Network
import XCTest
@testable import AHCore
@testable import AHProtocol
@testable import AHStore

private struct TestBrowser: DirectEndpointBrowsing {
    let updates = AsyncStream<[String: NWEndpoint]>.makeStream()
    func results() -> AsyncStream<[String: NWEndpoint]> { updates.stream }
}

private struct RejectReplacementStore: SecretStore {
    let base = MemorySecretStore()

    func get(_ account: String) -> Data? { base.get(account) }
    func delete(_ account: String) { base.delete(account) }
    func accounts(prefix: String) -> [String] { base.accounts(prefix: prefix) }

    func set(_ data: Data, for account: String) throws {
        if account.hasPrefix("pairing."), let old = get(account) {
            let decoder = JSONDecoder()
            if try decoder.decode(PairingRecord.self, from: old).p2m != decoder.decode(PairingRecord.self, from: data).p2m {
                throw SecretStoreError(status: -1)
            }
        }
        try base.set(data, for: account)
    }
}

/// Hold the first pair-key write so lifecycle changes happen during PairDone delivery.
private actor HeldPairDone: DirectStream {
    let stream: MemoryStream
    let gate = AsyncStream<Void>.makeStream()
    private(set) var attempted = false

    init(_ stream: MemoryStream) { self.stream = stream }

    func readSome(maxLength: Int) async throws -> Data { try await stream.readSome(maxLength: maxLength) }

    func write(_ bytes: Data) async throws {
        if !attempted, try AHEnvelope.parseFrame(Data(bytes.dropFirst(4))).kid == Wire.kidPair {
            attempted = true
            for await _ in gate.stream {}
        }
        try await stream.write(bytes)
    }

    nonisolated func cancel() {
        stream.cancel()
        gate.continuation.finish()
    }
}

private extension PhoneEngine {
    func persist(_ request: CachedRequest, item: OutboxItem) {
        store.saveRequest(request)
        requests[request.id] = RequestRuntime(cached: request, state: .pending)
        store.saveOutbox(item)
        outbox[item.id] = item
    }

    func useRace(_ dial: @escaping @Sendable ([DirectDialTarget]) -> DirectDialResult?) {
        dialDirect = { dial($0) }
    }

    func useDirect(_ browser: TestBrowser, dial: @escaping @Sendable ([DirectDialTarget]) -> DirectSocket?) {
        directBrowser = browser
        dialDirect = { targets in dial(targets).map { ($0, targets[0]) } }
    }
}

final class DirectModeTests: XCTestCase {
    private var id = Bytes.newId()
    private let caps = Caps(newTask: false, interject: true, watch: true, binary: true, localTransfer: true)
    private let relay = "https://relay.example.invalid"

    private func receive(_ socket: DirectSocket, key: Data, topic: String, kid: Int = Wire.kidPair) async throws -> Plain {
        let frame = try AHEnvelope.parseFrame(await socket.receive())
        XCTAssertEqual(frame.kid, kid)
        guard case .message(let plain) = try AHEnvelope.openMessage(key: key, scope: .topic(topic), frame: frame)
        else { throw BackendError.invalid("expected message") }
        return plain
    }

    private func send<M: WireMessage>(_ message: M, _ socket: DirectSocket, _ h: Harness,
                                      key: Data, ticket: String? = nil) async throws {
        let topic = ticket ?? Wire.topicDown(user: Wire.directUser, phoneId: h.phoneId)
        let frame = try Plain(message, nowMs: h.clock.nowMs()).sealed(
            key: key, scope: .topic(topic), sender: id, kid: ticket == nil ? Wire.kidPair : Wire.kidTicket
        )
        try await socket.send(frame, priority: .high)
    }

    private func pairDirect(
        _ h: Harness, browser: TestBrowser = TestBrowser(), reject: Bool = false,
        duringDone: ((HeldPairDone, DirectSocket) async throws -> Void)? = nil, bogusFirst: Bool = false
    ) async throws -> DirectSocket {
        let (phone, mac) = MemoryStream.pair()
        let socket = DirectSocket(connection: mac, readTimeout: 4)
        addTeardownBlock { socket.close() }
        let secret = Bytes.random(32), ticket = Bytes.newId(), pair = AHCrypto.KeyPair()
        let code = PairCode(v: Wire.proto, h: "", p: 0, w: 0, u: Wire.directUser, pw: "", r: relay,
                            m: id, mn: "Studio", t: ticket, ts: Bytes.b64u(secret), ek: Bytes.b64u(pair.publicKey),
                            x: h.clock.nowMs() / 1000 + 120, dm: true, dh: ["fd00::1"], dp: 45210, df: "mac.example.invalid")
        let held = HeldPairDone(phone)
        let holdDone = duringDone != nil
        await h.engine.useDirect(browser) { targets in
            XCTAssertEqual(targets, [.fixedHost("mac.example.invalid", 45210), .host("fd00::1", 45210)])
            return DirectSocket(connection: holdDone ? held : phone)
        }
        if bogusFirst {
            let (wrong, listener) = MemoryStream.pair()
            await h.engine.useRace { targets in
                if targets.count == 2 { return (DirectSocket(connection: wrong), targets[1]) }
                XCTAssertEqual(targets, [.fixedHost("mac.example.invalid", 45210)])
                return (DirectSocket(connection: phone), targets[0])
            }
            Task {
                _ = try? await DirectSocket(connection: listener).receive()
                listener.cancel()
            }
        }
        await h.engine.start()
        await h.engine.startPairing(code: code.encode())
        let topic = Wire.topicPair(user: Wire.directUser, ticketId: ticket)
        let key = AHCrypto.ticketKey(ticketSecret: secret, ticketId: ticket)
        let knock = try await receive(socket, key: key, topic: topic, kid: Wire.kidTicket)
        XCTAssertEqual(knock.t, Wire.T.pairRequest)
        let request = try knock.body(as: PairRequest.self)
        let pub = try XCTUnwrap(Bytes.b64uDecode(request.ek))
        let keys = AHCrypto.derivePairKeys(
            sharedSecret: try XCTUnwrap(pair.sharedSecret(with: pub)),
            context: AHCrypto.PairContext(macId: id, phoneId: request.phoneId, ticketId: ticket,
                                          ticketSecret: secret, macPublic: pair.publicKey, phonePublic: pub)
        )
        try await send(PairPending(macId: id), socket, h, key: key, ticket: topic)
        await eventually { await h.state().pairing?.stage == .macConfirming }
        if reject {
            try await send(PairReject(reason: "declined"), socket, h, key: key, ticket: topic)
            await eventually { await h.state().pairing?.stage == .failed(.rejected("declined")) }
            return socket
        }
        try await send(PairAccept(macId: id, macName: "Studio", caps: caps), socket, h, key: keys.m2p)
        if let duringDone {
            try await duringDone(held, socket)
            return socket
        }
        let up = Wire.topicUp(user: Wire.directUser, macId: id)
        let done = try await receive(socket, key: keys.p2m, topic: up)
        XCTAssertEqual(done.t, Wire.T.pairDone)
        XCTAssertEqual(try done.body(as: PairDone.self).handle, h.vault.pushRegistration(forRelay: relay)?.handle)
        let hello = try await receive(socket, key: keys.p2m, topic: up)
        XCTAssertEqual(hello.t, Wire.T.hello)
        XCTAssertFalse(try hello.body(as: Hello.self).trafficUsage)
        let ack = HelloAck(nonce: try hello.body(as: Hello.self).nonce, epoch: "epoch", macName: "Studio",
                           caps: caps, slot: SlotInfo(active: true, autoActivation: false),
                           directHosts: ["fd00::2"], directPort: 45211, directFixedHost: "new.example.invalid")
        try await send(ack, socket, h, key: keys.m2p)
        try await send(InboxSnapshot(epoch: ack.epoch, rev: 1, items: []), socket, h, key: keys.m2p)
        let pairedId = id
        await eventually { await h.state().macs.contains { $0.id == pairedId && $0.isDirectMode && $0.link == .online } }
        return socket
    }

    func testStandaloneSessionPushPreviewAndAddressRefresh() async throws {
        let h = Harness()
        await h.engine.updatePushToken(Data([1, 2, 3]))
        _ = try await pairDirect(h)
        let state = await h.state()
        XCTAssertEqual(state.syncStatus, .upToDate)
        XCTAssertEqual(state.listReadiness, .ready)
        XCTAssertEqual(state.phase, .idle)
        XCTAssertEqual(state.requestConnection(macId: id), .ready)
        XCTAssertFalse(h.phone.isConnected)
        XCTAssertNil(h.vault.broker)
        XCTAssertEqual(h.relay.lastRelayURL, relay)
        XCTAssertEqual(h.vault.pairing(macId: id)?.direct,
                       DirectEndpoint(port: 45211, fixedHost: "new.example.invalid", hosts: ["fd00::2"], relayUrl: relay))
        do {
            _ = try await h.engine.openLocalPreview(macId: id, broker: true)
            XCTFail("Broker fallback on a Direct Mac")
        } catch LocalPreviewError.unsupported {}
        let preview = try await h.engine.openLocalPreview(macId: id, broker: false)
        await preview.close()
        await h.engine.setForeground(false)
        let stopped = await h.state()
        XCTAssertEqual(stopped.macs.first?.link, .macOffline)
        let browsing = await h.engine.browserTask
        XCTAssertNil(browsing)
    }

    func testBrokerLossLeavesDirectSessionUsable() async throws {
        let h = Harness()
        await h.pair()
        let settings = try XCTUnwrap(h.vault.broker)
        let socket = try await pairDirect(h)
        XCTAssertEqual(h.vault.broker, settings)
        XCTAssertTrue(h.phone.isConnected)
        h.phone.drop()
        await eventually { await h.state().macs.contains { !$0.isDirectMode && $0.link == .brokerDown } }
        let state = await h.state()
        XCTAssertEqual(state.requestConnection(macId: id), .ready)
        let record = try XCTUnwrap(h.vault.pairing(macId: id))
        await h.engine.checkLink(macId: id)
        let resync = try await receive(socket, key: record.p2m, topic: Wire.topicUp(user: Wire.directUser, macId: id))
        XCTAssertEqual(try resync.body(as: Resync.self).stream, "inbox")
        try await send(MacInfo(macName: "Updated"), socket, h, key: record.m2p)
        await eventually { await h.state().macs.contains { $0.name == "Updated" && $0.link == .online } }
        await h.engine.setForeground(false)
    }

    func testAddBrokerAfterDirectAndWakeOnBonjour() async throws {
        let h = Harness(), browser = TestBrowser()
        let socket = try await pairDirect(h, browser: browser)
        await h.pair()
        await eventually { await h.state().macs.filter { $0.link == .online }.count == 2 }
        let (phone, mac) = MemoryStream.pair()
        let service = NWEndpoint.service(name: "Studio", type: "_askhuman._tcp", domain: "local.", interface: nil)
        await h.engine.useDirect(browser) { targets in
            XCTAssertEqual(targets.first, .bonjour(service))
            return DirectSocket(connection: phone)
        }
        socket.close()
        await eventually { await h.state().macs.contains { $0.isDirectMode && $0.link == .macOffline } }
        let state = await h.state()
        XCTAssertTrue(state.macs.contains { !$0.isDirectMode && $0.link == .online })
        browser.updates.continuation.yield([id: service])
        let record = try XCTUnwrap(h.vault.pairing(macId: id))
        let hello = try await receive(DirectSocket(connection: mac, readTimeout: 4), key: record.p2m,
                                      topic: Wire.topicUp(user: Wire.directUser, macId: id))
        XCTAssertEqual(hello.t, Wire.T.hello)
        await h.engine.setForeground(false)
    }

    func testStaleBrokerSettingsStayDormantAndDoNotBlockANewAccount() async throws {
        let h = Harness()
        let stale = BrokerSettings(host: "old.example.invalid", port: 8883, wsPort: 8084,
                                   username: "previous", password: "unused", relayUrl: "")
        h.vault.broker = stale
        let peer = try await pairDirect(h)
        XCTAssertEqual(h.vault.broker, stale)
        XCTAssertFalse(h.phone.isConnected)
        await h.engine.refresh()
        XCTAssertFalse(h.phone.isConnected)
        await h.pair()
        XCTAssertEqual(h.vault.broker?.username, "u1")
        await h.engine.unpair(macId: h.mac.macId)
        XCTAssertFalse(h.phone.isConnected)
        let state = await h.state()
        XCTAssertEqual(state.requestConnection(macId: id), .ready)
        let record = try XCTUnwrap(h.vault.pairing(macId: id))
        let up = Wire.topicUp(user: Wire.directUser, macId: id)
        for stream in ["inbox", "agents"] {
            let request = try await receive(peer, key: record.p2m, topic: up)
            XCTAssertEqual(try request.body(as: Resync.self).stream, stream)
        }
        await h.engine.forgetAll()
        let unpair = try await receive(peer, key: record.p2m, topic: up)
        XCTAssertEqual(unpair.t, Unpair.type)
        XCTAssertTrue(h.vault.pairings().isEmpty)
    }

    func testRePairKeepsAliasAndIcon() async throws {
        let h = Harness()
        _ = try await pairDirect(h)
        await h.engine.renameMac(macId: id, alias: "Desk")
        await h.engine.setMacIcon(macId: id, icon: DeviceIcon.macbook.rawValue)
        let old = try XCTUnwrap(h.vault.pairing(macId: id))
        _ = try await pairDirect(h)
        let record = try XCTUnwrap(h.vault.pairing(macId: id))
        XCTAssertNotEqual(record.m2p, old.m2p)
        XCTAssertEqual(record.alias, "Desk")
        XCTAssertEqual(record.iconOverride, DeviceIcon.macbook.rawValue)
        await h.engine.setForeground(false)
    }

    func testReplacementCommitsOnlyAfterDeliveryAndPreservesLocalData() async throws {
        enum Action { case saveFailure, writeFailure, cancel, background }
        for action in [Action.saveFailure, .writeFailure, .cancel, .background] {
            let h = action == .saveFailure ? Harness(secrets: RejectReplacementStore()) : Harness()
            _ = try await pairDirect(h)
            let original = try XCTUnwrap(h.vault.pairing(macId: id))
            let view = sampleAsk(), now = h.clock.now()
            let request = CachedRequest(macId: id, requestId: view.id, summary: await h.engine.summarize(view),
                                        view: view, receivedAt: now)
            let draft = Draft(answers: [DraftAnswer(text: "draft")], updatedAt: now)
            let item = OutboxItem(clientMsgId: Bytes.newId(), macId: id, kind: .answer, subject: view.id,
                                  type: AnswerSubmit.type, body: .object([:]), createdAt: now)
            let history = HistoryEntry(id: Bytes.newId(), macId: id, macName: original.macName, request: view,
                                       outcome: .answered, receivedAt: now, finishedAt: now)
            await h.engine.persist(request, item: item)
            h.store.saveDraft(draft, key: request.id)
            h.store.appendHistory(history, now: now)

            var expected = original
            _ = try await pairDirect(h, duringDone: { [self] held, peer in
                if action == .saveFailure {
                    await eventually { await h.state().pairing?.stage == .failed(.failed("Could not store the pairing keys.")) }
                    let attempted = await held.attempted
                    XCTAssertFalse(attempted)
                    return
                }
                await eventually { await held.attempted }
                let saved = try XCTUnwrap(h.vault.pairing(macId: id))
                XCTAssertNotEqual(saved.p2m, original.p2m)
                let live = await h.engine.macs[id]?.record
                XCTAssertEqual(live, original)
                switch action {
                case .cancel:
                    await h.engine.cancelPairing()
                    await h.engine.onMacInfo(id, MacInfo(macName: "Previous session"))
                    XCTAssertEqual(h.vault.pairing(macId: id), saved)
                case .background: await h.engine.setForeground(false)
                case .writeFailure: peer.close()
                case .saveFailure: return
                }
                let stage = await h.state().pairing?.stage
                XCTAssertEqual(stage, .finishing)
                held.gate.continuation.finish()
                if action == .writeFailure {
                    await eventually {
                        if case .failed = await h.state().pairing?.stage { return true }
                        return false
                    }
                } else {
                    let up = Wire.topicUp(user: Wire.directUser, macId: id)
                    let done = try await receive(peer, key: saved.p2m, topic: up)
                    XCTAssertEqual(done.t, PairDone.type)
                    await eventually { await h.state().pairing?.stage == .done(macId: self.id) }
                    expected = saved
                    if action == .background {
                        let background = await h.state()
                        XCTAssertEqual(background.macs.first?.link, .macOffline)
                    } else {
                        let hello = try await receive(peer, key: saved.p2m, topic: up)
                        XCTAssertEqual(hello.t, Hello.type)
                    }
                }
            })
            let runtime = await h.engine.macs[id]?.record
            XCTAssertEqual(runtime, expected)
            XCTAssertEqual(h.vault.pairing(macId: id), expected)
            XCTAssertEqual(h.store.cachedRequests(), [request])
            XCTAssertEqual(h.store.draft(key: request.id), draft)
            XCTAssertEqual(h.store.history(), [history])
            XCTAssertEqual(h.store.outboxItems(), [item])
            let pending = await h.engine.outbox[item.id]
            XCTAssertEqual(pending, item)
            await h.engine.setForeground(false)
        }
    }

    func testFailedFirstPairDoneRemovesOnlyTheUnconfirmedKeys() async throws {
        let h = Harness()
        _ = try await pairDirect(h, duringDone: { [self] held, peer in
            await eventually { await held.attempted }
            XCTAssertNotNil(h.vault.pairing(macId: id))
            peer.close()
            held.gate.continuation.finish()
            await eventually {
                if case .failed = await h.state().pairing?.stage { return true }
                return false
            }
        })
        XCTAssertNil(h.vault.pairing(macId: id))
        let state = await h.state()
        XCTAssertTrue(state.macs.isEmpty)
    }

    func testSwitchFromDirectUsesRetainedBrokerPresence() async throws {
        let h = Harness()
        id = h.mac.macId
        _ = try await pairDirect(h)
        await h.mac.start(password: "pw")
        await h.engine.startPairing(code: h.mac.startPairing(password: "pw"))
        await eventually { await h.engine.presenceCache[h.mac.macId]?.o == 1 && h.mac.sas != nil }
        await h.mac.allow()
        await eventually { await h.state().macs.contains { !$0.isDirectMode && $0.link == .online } }
        await h.engine.setForeground(false)
    }

    func testLastBrokerMacSwitchesToDirectWithoutLosingSettings() async throws {
        let h = Harness()
        await h.pair()
        id = h.mac.macId
        let settings = try XCTUnwrap(h.vault.broker)
        _ = try await pairDirect(h)
        let state = await h.state()
        XCTAssertFalse(h.phone.isConnected)
        XCTAssertEqual(state.phase, .idle)
        XCTAssertEqual(h.vault.broker, settings)
        XCTAssertEqual(state.macs.first?.link, .online)
        await h.engine.setForeground(false)
    }

    func testEachMacReceivesItsOwnRelayHandle() async throws {
        let h = Harness()
        let first = "https://one.example.invalid"
        await h.pair(relayUrl: first)
        await h.engine.updatePushToken(Data([1]))
        await eventually { h.mac.count(PushRegister.type) == 1 }
        let peer = try await pairDirect(h)
        let record = try XCTUnwrap(h.vault.pairing(macId: id))
        let register = try await receive(peer, key: record.p2m, topic: Wire.topicUp(user: Wire.directUser, macId: id))
        XCTAssertEqual(try register.body(as: PushRegister.self).handle, "v1.handle-2")
        XCTAssertEqual(try h.mac.received(PushRegister.type)[0].body(as: PushRegister.self).handle, "v1.handle-1")
        XCTAssertEqual(h.vault.pushRegistration(forRelay: " HTTPS://ONE.EXAMPLE.INVALID/// ")?.handle, "v1.handle-1")
        XCTAssertEqual(h.vault.pushRegistration(forRelay: relay)?.handle, "v1.handle-2")
        XCTAssertEqual(h.relay.calls, 2)
        await h.engine.forgetAll()
        XCTAssertNil(h.vault.pushRegistration(forRelay: relay))
    }

    func testDirectOnlyIgnoresUnusedBrokerRelay() async throws {
        let h = Harness()
        h.vault.broker = BrokerSettings(host: "old.example.invalid", port: 8883, wsPort: 8084, username: "old",
                                        password: "unused", relayUrl: "https://old.example.invalid")
        await h.engine.start()
        await h.engine.updatePushToken(Data([2]))
        XCTAssertEqual(h.relay.calls, 0)
        _ = try await pairDirect(h)
        XCTAssertEqual(h.relay.calls, 1)
        XCTAssertEqual(h.relay.lastRelayURL, relay)
        await h.engine.setForeground(false)
    }

    func testWrongTCPWinnerFallsThroughForPairingAndReconnect() async throws {
        let h = Harness()
        let peer = try await pairDirect(h, bogusFirst: true)
        let record = try XCTUnwrap(h.vault.pairing(macId: id))
        let (wrong, listener) = MemoryStream.pair(), (phone, mac) = MemoryStream.pair()
        await h.engine.useRace { targets in
            if targets.count == 2 { return (DirectSocket(connection: wrong), targets[1]) }
            XCTAssertEqual(targets, [.fixedHost("new.example.invalid", 45211)])
            return (DirectSocket(connection: phone), targets[0])
        }
        peer.close()
        await eventually { await h.state().macs.first?.link == .macOffline }
        await h.engine.refresh()
        let up = Wire.topicUp(user: Wire.directUser, macId: id)
        let first = try await receive(DirectSocket(connection: listener, readTimeout: 4), key: record.p2m, topic: up)
        XCTAssertEqual(first.t, Hello.type)
        // A silent TCP winner must not get the ordinary multi-round Hello retries.
        await h.advance(until: { await h.engine.remainingTargets[self.id]?.isEmpty == true }, step: 0.25,
                        limit: 3.75, "try the next address before the first normal Hello timeout")
        listener.cancel()
        let real = DirectSocket(connection: mac, readTimeout: 4)
        let hello = try await receive(real, key: record.p2m, topic: up)
        let ack = HelloAck(nonce: try hello.body(as: Hello.self).nonce, epoch: "new", macName: "Studio",
                           caps: caps, slot: SlotInfo(active: true, autoActivation: false), directPort: 45211)
        try await send(ack, real, h, key: record.m2p)
        try await send(InboxSnapshot(epoch: ack.epoch, rev: 1, items: []), real, h, key: record.m2p)
        await eventually { await h.state().macs.first?.link == .online }
        XCTAssertNil(h.vault.pairing(macId: id)?.direct?.fixedHost)
        await h.engine.setForeground(false)
    }

    func testRejectedPairingDoesNotStoreKeys() async throws {
        let h = Harness()
        _ = try await pairDirect(h, reject: true)
        XCTAssertTrue(h.vault.pairings().isEmpty)
        XCTAssertNil(h.vault.broker)
    }

    func testExportKeepsOnlyExportingDirectStreamInBackgroundUntilCompletion() async throws {
        let h = Harness()
        await h.pair()
        let other = id
        _ = try await pairDirect(h)
        id = Bytes.newId()
        let peer = try await pairDirect(h)
        let record = try XCTUnwrap(h.vault.pairing(macId: id))
        let asset = AssetRef(assetId: Bytes.newId(), name: "report.csv", size: 3, mime: "text/csv", isImage: false)
        let export = Task { try await h.engine.downloadForExport(macId: id, asset: asset) { _ in } }
        let request = try await receive(peer, key: record.p2m, topic: Wire.topicUp(user: Wire.directUser, macId: id))
        XCTAssertEqual(try request.body(as: AssetGet.self).assetId, asset.assetId)
        await h.engine.setForeground(false)
        let background = await h.state()
        XCTAssertEqual(background.macs.first { $0.id == other }?.link, .macOffline)
        XCTAssertFalse(h.phone.isConnected)
        XCTAssertEqual(h.presence(of: h.phoneId)?.o, 0)
        let up = Wire.topicUp(user: Wire.directUser, macId: id)
        let hello = try await receive(peer, key: record.p2m, topic: up)
        XCTAssertEqual(try hello.body(as: Hello.self).foreground, false)
        let data = Data("1,2".utf8)
        let hash = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
        try await send(AssetChunk(assetId: asset.assetId, index: 0, total: 1, size: 3, sha256: hash, data: Bytes.b64u(data)),
                       peer, h, key: record.m2p)
        let url = try await export.value
        XCTAssertEqual(try Data(contentsOf: url), data)
        let state = await h.state()
        XCTAssertEqual(state.macs.first { $0.id == id }?.link, .macOffline)
        XCTAssertEqual(h.presence(of: h.phoneId)?.o, 0)
    }

    func testForegroundReturnRestoresDirectPresenceDuringAnExport() async throws {
        let h = Harness()
        let peer = try await pairDirect(h)
        let record = try XCTUnwrap(h.vault.pairing(macId: id))
        let up = Wire.topicUp(user: Wire.directUser, macId: id)
        let asset = AssetRef(assetId: Bytes.newId(), name: "sample.csv", size: 3, mime: "text/csv", isImage: false)
        let export = Task { try await h.engine.downloadForExport(macId: id, asset: asset) { _ in } }
        let request = try await receive(peer, key: record.p2m, topic: up)
        XCTAssertEqual(request.t, AssetGet.type)
        await h.engine.setForeground(false)
        let background = try await receive(peer, key: record.p2m, topic: up)
        XCTAssertEqual(try background.body(as: Hello.self).foreground, false)
        await h.engine.setForeground(true)
        let active = try await receive(peer, key: record.p2m, topic: up)
        XCTAssertNil(try active.body(as: Hello.self).foreground)
        export.cancel()
        _ = await export.result
        await h.engine.setForeground(false)
    }

    func testInvalidDirectCodeCannotUseBrokerCredentials() async throws {
        let h = Harness()
        await h.engine.start()
        var code = try XCTUnwrap(PairCode.decode(h.mac.startPairing(password: "pw")))
        code.dm = true
        code.dp = 45210
        await h.engine.startPairing(code: code.encode())
        let wrongUser = await h.state()
        XCTAssertEqual(wrongUser.pairing?.stage, .failed(.invalidCode))
        code.u = Wire.directUser
        code.dp = 0
        await h.engine.startPairing(code: code.encode())
        let missingPort = await h.state()
        XCTAssertEqual(missingPort.pairing?.stage, .failed(.invalidCode))
        XCTAssertFalse(h.phone.isConnected)
    }

    func testFixedHostValidation() {
        let label = String(repeating: "a", count: 63)
        let longest = [label, label, label, String(label.dropLast(2))].joined(separator: ".")
        for host in [
            "", "bad host", "https://mac.example.invalid", "127.0.0.1", "127.1.2.3", "0.0.0.0", "224.0.0.1",
            "239.1.2.3", "::", "::1", "ff02::1", "bad..host", ".leading", "-bad.local", "bad-.local", "bad.local..",
            "abc_def", "123.456", label + "x.local", longest + "x", "::ffff:127.0.0.1", "::ffff:0.0.0.0", "::ffff:224.0.0.1"
        ] {
            XCTAssertNil(DirectDialTarget.fixedHost(host, 1234).endpoint(allowLoopback: false), host)
        }
        for host in ["mac.example.invalid", "mac-2.example.invalid.", longest, "192.0.2.1", "2001:db8::1", "::ffff:192.0.2.1"] {
            XCTAssertNotNil(DirectDialTarget.fixedHost(host, 1234).endpoint(allowLoopback: false), host)
            XCTAssertNil(DirectDialTarget.host(host, 1234).endpoint(allowLoopback: false))
        }
        for host in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            XCTAssertNotNil(DirectDialTarget.fixedHost(host, 1234).endpoint(allowLoopback: true), host)
        }
        XCTAssertNil(DirectDialTarget.host("mac.example.invalid", 1234).endpoint(allowLoopback: false))
    }
}
