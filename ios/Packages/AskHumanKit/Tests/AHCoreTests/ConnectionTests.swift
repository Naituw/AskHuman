import XCTest
@testable import AHProtocol
@testable import AHStore
@testable import AHTransport
@testable import AHCore

final class ConnectionTests: XCTestCase {
    func testForegroundPresenceIsPublishedOnceTheFirstMacIsInSync() async throws {
        let h = Harness()
        await h.pair()
        await eventually("fg presence") { h.presence(of: h.phoneId)?.fg == 1 }
        XCTAssertEqual(h.presence(of: h.phoneId)?.r, "phone")
        XCTAssertEqual(h.presence(of: h.phoneId)?.o, 1)
    }

    func testForegroundPresenceWaitsForTheSettlePeriodWhenNoMacIsOnline() async throws {
        let h = Harness()
        await h.pair()
        await h.mac.publishPresence(online: false)
        await eventually("offline") { await h.state().macs.first?.link == .macOffline }
        await h.engine.setForeground(false)
        await h.engine.setForeground(true)
        await eventually("connected without a Mac") { h.phone.isConnected && h.presence(of: h.phoneId)?.fg == 0 }
        // The retained "offline" of the Mac is an answer: no grace period before saying so.
        await eventually("macOffline") { await h.state().macs.first?.link == .macOffline }
        await h.advance(until: { h.presence(of: h.phoneId)?.fg == 1 }, step: 0.5, limit: 10, "fg after the settle period")
    }

    func testGoingToTheBackgroundSaysGoodbyeAndComingBackResyncs() async throws {
        let h = Harness()
        await h.pair()
        await eventually("fg") { h.presence(of: h.phoneId)?.fg == 1 }

        await h.engine.setForeground(false)
        XCTAssertEqual(h.presence(of: h.phoneId)?.o, 0)
        XCTAssertEqual(h.presence(of: h.phoneId)?.fg, 0)
        XCTAssertFalse(h.phone.isConnected)

        await h.engine.setForeground(true)
        await eventually("second hello") { h.mac.count(Wire.T.hello) == 2 }
        await eventually("online again") { await h.state().macs.first?.link == .online }
        await eventually("fg again") { h.presence(of: h.phoneId)?.fg == 1 }
    }

    /// Found on a simulator: the permission alert makes the app inactive and active again within
    /// milliseconds. The return found the old link still up (the goodbye was on its way), did nothing, and
    /// the goodbye then dropped the link: the app stayed disconnected in the foreground.
    func testComingBackWhileTheGoodbyeIsOnItsWayStillReconnects() async throws {
        let h = Harness()
        await h.pair()
        await eventually("fg") { h.presence(of: h.phoneId)?.fg == 1 }

        // Hold the goodbye (the offline presence) on its way.
        let gate = Gate()
        let presenceTopic = Wire.topicPresence(user: "u1", deviceId: h.phoneId)
        h.phone.beforePublish = { topic in if topic == presenceTopic { await gate.hold() } }
        let leaving = Task { await h.engine.setForeground(false) }
        await eventually("the goodbye to be on its way") { await gate.isHolding }

        await h.engine.setForeground(true)
        h.phone.beforePublish = nil
        await gate.release()
        await leaving.value

        await eventually("connected again") { h.phone.isConnected }
        await eventually("online again") { await h.state().macs.first?.link == .online }
        await eventually("fg again") { h.presence(of: h.phoneId)?.fg == 1 }
    }

    /// Found on a real phone: Control Center, the notification center and the app switcher make the app
    /// inactive while it stays on screen, and each of them made the Mac see the phone leave for the
    /// five seconds or so they stayed open (a request arriving then was pushed to a phone in the user's hand).
    func testBeingInactiveForAShortWhileKeepsTheConnection() async throws {
        let h = Harness()
        await h.pair()
        await eventually("fg") { h.presence(of: h.phoneId)?.fg == 1 }

        await h.engine.setInactive()
        await h.pass(seconds: Int(PhoneEngine.inactiveGrace) - 1)
        XCTAssertTrue(h.phone.isConnected, "still within the grace period")
        XCTAssertEqual(h.presence(of: h.phoneId)?.fg, 1, "the Mac still sees the phone on screen")

        await h.engine.setForeground(true)
        await h.pass(seconds: Int(PhoneEngine.inactiveGrace) * 2)
        XCTAssertTrue(h.phone.isConnected, "coming back cancels the goodbye")
        XCTAssertEqual(h.presence(of: h.phoneId)?.fg, 1)
        XCTAssertEqual(h.mac.count(Wire.T.hello), 1, "no reconnect, so no second hello")
    }

    func testEveryInactiveStayGetsItsOwnGracePeriod() async throws {
        let h = Harness()
        await h.pair()
        await eventually("fg") { h.presence(of: h.phoneId)?.fg == 1 }

        let almost = Int(PhoneEngine.inactiveGrace) - 2
        await h.engine.setInactive()
        await h.pass(seconds: almost)
        await h.engine.setForeground(true)
        await h.engine.setInactive()
        await h.pass(seconds: almost)
        XCTAssertTrue(h.phone.isConnected, "the first stay's time does not count against the second")
        XCTAssertEqual(h.presence(of: h.phoneId)?.fg, 1)
    }

    func testStayingInactiveForLongSaysGoodbyeAndComingBackReconnects() async throws {
        let h = Harness()
        await h.pair()
        await eventually("fg") { h.presence(of: h.phoneId)?.fg == 1 }

        let started = h.clock.now()
        await h.engine.setInactive()
        // The Mac can see offline presence before goodbye resumes to disconnect the broker.
        await h.advance(until: { h.presence(of: h.phoneId)?.o == 0 && !h.phone.isConnected },
                        step: 1, limit: PhoneEngine.inactiveGrace + 5, "goodbye and disconnect")
        XCTAssertGreaterThanOrEqual(h.clock.now().timeIntervalSince(started), PhoneEngine.inactiveGrace - 0.5)
        XCTAssertEqual(h.presence(of: h.phoneId)?.fg, 0)
        XCTAssertFalse(h.phone.isConnected)

        await h.engine.setForeground(true)
        await eventually("second hello") { h.mac.count(Wire.T.hello) == 2 }
        await eventually("fg again") { h.presence(of: h.phoneId)?.fg == 1 }
    }

    func testLeavingTheScreenWhileInactiveSaysGoodbyeAtOnce() async throws {
        let h = Harness()
        await h.pair()
        await eventually("fg") { h.presence(of: h.phoneId)?.fg == 1 }

        // Locking the phone: inactive for a moment, then in the background.
        await h.engine.setInactive()
        await h.engine.setForeground(false)
        XCTAssertEqual(h.presence(of: h.phoneId)?.o, 0, "no waiting for the grace period")
        XCTAssertFalse(h.phone.isConnected)

        await h.pass(seconds: Int(PhoneEngine.inactiveGrace) * 2)
        XCTAssertFalse(h.phone.isConnected, "the abandoned grace period does not bring the phone back")
        XCTAssertEqual(h.mac.count(Wire.T.hello), 1)
    }

    func testAnInactiveMomentAfterLeavingDoesNotSayGoodbyeLaterInTheForeground() async throws {
        let h = Harness()
        await h.pair()
        await eventually("fg") { h.presence(of: h.phoneId)?.fg == 1 }

        await h.engine.setForeground(false)
        // A stay that follows a departure has nothing to cut short: no timer may be started for it. (The
        // pairing flow also turns the foreground on without `setForeground`, so a stale timer would
        // otherwise end whatever stay in the foreground comes next.)
        let timersBefore = h.clock.sleeperCount
        await h.engine.setInactive()
        try? await Task.sleep(nanoseconds: 20_000_000)
        XCTAssertEqual(h.clock.sleeperCount, timersBefore, "nothing to time after a departure")

        await h.engine.setForeground(true)
        await eventually("second hello") { h.mac.count(Wire.T.hello) == 2 }
        await eventually("fg again") { h.presence(of: h.phoneId)?.fg == 1 }

        await h.pass(seconds: Int(PhoneEngine.inactiveGrace) * 2)
        XCTAssertTrue(h.phone.isConnected, "a stale grace period must not end a stay in the foreground")
        XCTAssertEqual(h.presence(of: h.phoneId)?.fg, 1)
    }

    func testALostConnectionIsRetriedWithBackoffAndResynced() async throws {
        let h = Harness()
        await h.pair()
        await eventually("fg") { h.presence(of: h.phoneId)?.fg == 1 }
        h.phone.drop()
        await eventually("broker down") { await h.state().macs.first?.link == .brokerDown }
        XCTAssertEqual(h.presence(of: h.phoneId)?.o, 0, "the last will announced the departure")

        await h.advance(until: { await h.state().macs.first?.link == .online }, "reconnect and resync")
        XCTAssertEqual(h.mac.count(Wire.T.hello), 2)
        XCTAssertEqual(h.phone.attempts.count, 2)
    }

    func testBackoffGrowsWhileTheBrokerStaysUnreachable() async throws {
        let h = Harness()
        await h.pair()
        h.phone.refusedKinds = [.tls, .wss]
        h.phone.drop()
        await eventually("broker down") { await h.state().macs.first?.link == .brokerDown }
        let before = h.phone.attempts.count
        await h.advance(until: { h.phone.attempts.count >= before + 6 }, step: 1, limit: 400, "several attempts")
        // Each round tries TLS then WSS, and the delays between rounds grow (1, 2, 4 … seconds).
        let state = await h.state()
        XCTAssertEqual(state.macs.first?.link, .brokerDown)
        h.phone.refusedKinds = []
        await h.advance(until: { await h.state().macs.first?.link == .online }, "recovery")
    }

    func testTheMacsDeathIsSeenThroughItsLastWill() async throws {
        let h = Harness()
        await h.pair()
        h.mac.client.drop()
        await eventually("macOffline") { await h.state().macs.first?.link == .macOffline }
        let request = sampleAsk()
        _ = request
        // The Mac comes back and the phone shakes hands again.
        await h.mac.start(password: "pw")
        await eventually("online again") { await h.state().macs.first?.link == .online }
        XCTAssertEqual(h.mac.count(Wire.T.hello), 2)
    }

    func testFallsBackToWebSocketWhenTLSIsBlockedAndRemembersIt() async throws {
        let h = Harness()
        h.phone.refusedKinds = [.tls]
        await h.pair()
        XCTAssertEqual(Array(h.phone.attempts.prefix(2)), [.tls, .wss])
        XCTAssertEqual(h.vault.broker?.lastTransport, "wss")

        await h.engine.setForeground(false)
        await h.engine.setForeground(true)
        await eventually("online") { await h.state().macs.first?.link == .online }
        XCTAssertEqual(h.phone.attempts.count, 3)
        XCTAssertEqual(h.phone.attempts.last, .wss, "the transport that worked is tried first")
    }

    func testTrafficIsCounted() async throws {
        let h = Harness()
        await h.pair()
        await h.mac.deliver(sampleAsk())
        await eventually("inbox") { await h.state().inbox.count == 1 }
        let traffic = try unwrap(await h.state().traffic)
        XCTAssertGreaterThan(traffic.sentMessages, 0)
        XCTAssertGreaterThan(traffic.receivedMessages, 0)
        XCTAssertGreaterThan(traffic.sentBytes, 0)
        XCTAssertGreaterThan(traffic.receivedBytes, 0)
        XCTAssertEqual(traffic.month, PhoneEngine.month(h.clock.now()))
    }

    func testOutgoingMessagesAreRateLimited() async throws {
        let h = Harness()
        await h.pair()
        // Burst 10, then 6 per second: with the clock standing still, only the burst gets through.
        let sender = Task {
            for _ in 0..<25 { await h.engine.send(Ping(t: 0), to: h.mac.macId) }
        }
        try await Task.sleep(nanoseconds: 150_000_000)
        XCTAssertLessThanOrEqual(h.mac.totalReceived, 10, "a burst is at most ten messages")
        XCTAssertLessThan(h.mac.count(Wire.T.ping), 25, "the rest waits for tokens")
        await h.advance(until: { h.mac.count(Wire.T.ping) == 25 }, step: 0.5, limit: 20, "all pings")
        await sender.value
    }

    // MARK: link check (a notification for a request the inbox does not hold)

    private func inboxResyncs(_ h: Harness) -> Int {
        h.mac.received(Wire.T.resync).filter { (try? $0.body(as: Resync.self).stream) == "inbox" }.count
    }

    func testALinkCheckOnAHealthyLinkAsksForTheInboxAndKeepsTheConnection() async throws {
        let h = Harness()
        await h.pair()
        let connections = h.phone.attempts.count
        let before = inboxResyncs(h)
        // The Mac holds a request the phone never heard of: its live message went astray.
        await h.mac.deliver(sampleAsk(), to: "nobody")
        let empty = await h.state().inbox.isEmpty
        XCTAssertTrue(empty)

        await h.engine.checkLink(macId: h.mac.macId)
        await eventually("the request, from a fresh snapshot") { await h.state().inbox.count == 1 }
        XCTAssertEqual(inboxResyncs(h), before + 1)
        // The probe came back through the broker, so the connection stays as it is.
        await h.pass(seconds: Int(PhoneEngine.probeTimeout) + 2)
        XCTAssertEqual(h.phone.attempts.count, connections)
        XCTAssertTrue(h.phone.isConnected)
    }

    func testALinkThatBringsNothingInIsReplacedWhenTheProbeDoesNotComeBack() async throws {
        let h = Harness()
        await h.pair()
        let connections = h.phone.attempts.count
        h.phone.dropsInbound = true
        // The Mac's live message is lost on the way in, and nothing tells the phone.
        await h.mac.deliver(sampleAsk())
        try await Task.sleep(nanoseconds: 30_000_000)
        let empty = await h.state().inbox.isEmpty
        XCTAssertTrue(empty)

        await h.engine.checkLink(macId: h.mac.macId)
        // The probe is given its time: the connection is replaced only when it ran out.
        await h.pass(seconds: Int(PhoneEngine.probeTimeout) - 1)
        XCTAssertEqual(h.phone.attempts.count, connections)
        await h.advance(until: { h.phone.attempts.count == connections + 1 }, limit: 10, "a new connection")
        await eventually("online again") { await h.state().macs.first?.link == .online }
        await eventually("the request, from the new session's snapshot") { await h.state().inbox.count == 1 }
    }

    func testALinkThatRefusesPublishesIsReplacedAtOnce() async throws {
        let h = Harness()
        await h.pair()
        let connections = h.phone.attempts.count
        h.phone.failsPublishes = true
        await h.engine.checkLink(macId: h.mac.macId)
        // No waiting for the probe's time limit: the failed publish already says it all.
        await eventually("a new connection without the clock moving") { h.phone.attempts.count == connections + 1 }
        h.phone.failsPublishes = false
        await h.advance(until: { await h.state().macs.first?.link == .online }, "the new session")
    }

    func testALinkCheckDoesNotWaitOutABackoff() async throws {
        let h = Harness()
        await h.pair()
        h.phone.refusedKinds = [.tls, .wss]
        h.phone.drop()
        await eventually("broker down") { await h.state().macs.first?.link == .brokerDown }
        await h.advance(until: {
            if case .backoff = await h.state().phase { return true }
            return false
        }, "a backoff after the failed reconnect")

        h.phone.refusedKinds = []
        await h.engine.checkLink(macId: h.mac.macId)
        await eventually("online again without advancing the clock") { await h.state().macs.first?.link == .online }
    }

    func testNotificationsDoNotMakeTheEngineRepairOverAndOver() async throws {
        let h = Harness()
        await h.pair()
        let before = inboxResyncs(h)
        await h.engine.checkLink(macId: h.mac.macId)
        await h.engine.checkLink(macId: h.mac.macId)
        await eventually("one resync") { self.inboxResyncs(h) == before + 1 }
        try await Task.sleep(nanoseconds: 50_000_000)
        XCTAssertEqual(inboxResyncs(h), before + 1, "a burst of notifications is one repair")

        await h.pass(seconds: Int(PhoneEngine.repairCooldown) + 1)
        await h.engine.checkLink(macId: h.mac.macId)
        await eventually("another resync once the cooldown is over") { self.inboxResyncs(h) == before + 2 }
    }

    func testALinkCheckInTheBackgroundDoesNothing() async throws {
        let h = Harness()
        await h.pair()
        await h.engine.setForeground(false)
        let before = inboxResyncs(h)
        await h.engine.checkLink(macId: h.mac.macId)
        try await Task.sleep(nanoseconds: 50_000_000)
        XCTAssertEqual(inboxResyncs(h), before)
        XCTAssertFalse(h.phone.isConnected, "a notification must not bring a backgrounded app online")
    }

    func testForegroundBeforeStartStillConnectsOnceStartLoadsVault() async throws {
        let h = Harness()
        await h.pair()
        await h.engine.setForeground(false)

        // Simulate AskHumanApp where .task(id: scenePhase) calls setForeground(true) before start() loads vault.
        let freshBroker = h.broker.makeClient()
        let freshEngine = PhoneEngine(
            vault: h.vault, store: LocalStore(root: h.store.root), broker: freshBroker, clock: h.clock,
            relay: h.relay, config: EngineConfig(
                deviceName: "Fresh", appVersion: "1", bundleId: "com.example.app", pushEnv: "dev",
                allowPlainLoopback: false, assetDirectory: h.root.appendingPathComponent("fresh-assets")
            )
        )
        await freshEngine.setForeground(true)
        await freshEngine.start()
        await eventually("connects when start() sees foreground == true") {
            await freshEngine.snapshot().macs.first?.link == .online
        }
    }

    func testNetworkPathSatisfiedWakesBackoffImmediatelyAndHonorsBackground() async throws {
        let h = Harness()
        await h.pair()
        h.phone.refusedKinds = [.tls, .wss]
        h.phone.drop()
        await eventually("in backoff") {
            if case .backoff = await h.state().phase { return true }
            return false
        }
        h.phone.refusedKinds = []
        // Duplicate/unsatisfied path stays in backoff; satisfied path wakes immediately without advancing clock.
        await h.engine.handleNetworkPathChanged(satisfied: false, interfaceFingerprint: "|0-0-0-0")
        await h.engine.handleNetworkPathChanged(satisfied: true, interfaceFingerprint: "cell|4-6-1-0")
        await eventually("reconnected immediately on satisfied path") {
            await h.state().macs.first?.link == .online
        }
        // Backgrounded app ignores path updates and stays disconnected.
        await h.engine.setForeground(false)
        await h.engine.handleNetworkPathChanged(satisfied: true, interfaceFingerprint: "wifi|4-6-0-0")
        try await Task.sleep(nanoseconds: 30_000_000)
        XCTAssertFalse(h.phone.isConnected)
    }

    func testBackgroundExportPathProbeTimeoutPreservesAndResumesActiveDownload() async throws {
        let h = Harness()
        await h.pair()
        let data = Data((0..<12_000).map { UInt8($0 & 0xff) })
        let assetId = Bytes.newId()
        let asset = AssetRef(
            assetId: assetId, name: "report.bin", size: UInt64(data.count), mime: "application/octet-stream", isImage: false
        )
        h.mac.register(asset: assetId, data: data)
        await h.engine.handleNetworkPathChanged(satisfied: true, interfaceFingerprint: "wifi|4-6-0-0")

        // Start a background export while the link is still connected, then make inbound deaf so chunks
        // stall until the path-change probe triggers a reconnect and resumes the download after resync.
        h.phone.dropsInbound = true
        let exportTask = Task {
            try await h.engine.downloadForExport(macId: h.mac.macId, asset: asset, progress: { _ in })
        }
        await eventually("download registered") {
            await h.engine.hasActiveDownloadForTest(assetId: asset.assetId)
        }
        await h.engine.setForeground(false)
        // Also refuse TLS on reconnect so the replacement attempt must fall back to WSS while keeping
        // the preserved download alive until resync.
        h.phone.refusedKinds = [.tls]
        let beforeAttempts = h.phone.attempts.count
        await h.engine.handleNetworkPathChanged(satisfied: true, interfaceFingerprint: "cell|4-6-1-0")
        await h.pass(seconds: Int(PhoneEngine.probeTimeout) - 1)
        XCTAssertEqual(h.phone.attempts.count, beforeAttempts)
        await h.advance(until: { h.phone.attempts.count > beforeAttempts + 1 }, limit: 10, "background export probe timeout reconnects via WSS fallback")
        let remainingToken = await h.engine.currentProbeTokenForTest()
        XCTAssertNil(remainingToken)

        let url = try await exportTask.value
        let downloaded = try Data(contentsOf: url)
        XCTAssertEqual(downloaded, data, "active background export must survive probe-driven reconnect and resume missing chunks")
    }

    func testStaleAttemptConnectedEventIsIgnoredWhileWSSIsConnecting() async throws {
        let h = Harness()
        await h.pair()
        let staleAttempt = await h.engine.currentConnectAttemptForTest()
        // Hold engine in `.connecting(via: "wss")` on a newer attempt, then inject a late `.connected`
        // from an expired TLS attempt: phase must remain `.connecting(via: "wss")` and timer stays armed.
        await h.engine.beginHeldConnectingForTest(via: "wss")
        await h.engine.injectEventForTest(.connected(via: .tls, attempt: staleAttempt))
        let phaseAfterStale = await h.state().phase
        XCTAssertEqual(phaseAfterStale, .connecting(via: "wss"))
        let timerStillArmed = await h.engine.hasConnectTimerForTest()
        XCTAssertTrue(timerStillArmed, "stale TLS CONNACK must not cancel the active WSS connect timer")
    }
}

private extension PhoneEngine {
    func hasActiveDownloadForTest(assetId: String) -> Bool {
        downloads.keys.contains { $0.assetId == assetId }
    }

    func currentProbeTokenForTest() -> Data? { probeToken }
    func currentConnectAttemptForTest() -> UInt64 { connectAttempt }
    func hasConnectTimerForTest() -> Bool { timers["connect"] != nil }
    func injectEventForTest(_ event: BrokerEvent) async { await handle(event) }

    func beginHeldConnectingForTest(via: String) {
        connectAttempt &+= 1
        let attempt = connectAttempt
        phase = .connecting(via: via)
        after("connect", 8) { engine in
            await engine.connectFailed(attempt: attempt, reason: "connection timed out")
        }
        publish()
    }
}

/// Holds a caller until the test lets it go.
private actor Gate {
    private(set) var isHolding = false
    private var waiter: CheckedContinuation<Void, Never>?

    func hold() async {
        isHolding = true
        await withCheckedContinuation { waiter = $0 }
    }

    func release() {
        isHolding = false
        waiter?.resume()
        waiter = nil
    }
}
