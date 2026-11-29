import XCTest
@testable import AHProtocol
import AHStore
@testable import AHCore

final class EngineTrafficTests: XCTestCase {
    func testLiveCountersAreSavedAndMacRecordsSurviveRemoval() async throws {
        let h = Harness()
        h.mac.caps.trafficUsage = true
        await h.pair()
        let state = await h.state()
        let broker = TrafficRecord.brokerId(try XCTUnwrap(state.brokerHost))
        let month = PhoneEngine.month(h.clock.now())
        let local = try XCTUnwrap(state.traffic)
        XCTAssertGreaterThan(local.receivedBytes, 0)
        XCTAssertGreaterThanOrEqual(h.store.traffic(month: month, broker: broker).receivedBytes, local.receivedBytes)
        let a = TrafficRecord(broker: broker, month: month, macId: h.mac.macId, bytesOut: 100, updatedAt: h.clock.nowMs())
        let b = TrafficRecord(broker: broker, month: month, macId: Bytes.newId(), bytesOut: 50, updatedAt: h.clock.nowMs())
        await h.mac.sendDown(TrafficSync(records: [a, b]), to: h.phoneId)
        await eventually("two owners") { await h.state().brokerTraffic?.records.filter { $0.kind == "mac" }.count == 2 }
        await h.mac.sendDown(TrafficSync(records: [a, b]), to: h.phoneId)
        await eventually("remote records stay stable") {
            await h.state().brokerTraffic?.records.filter { $0.kind == "mac" }.reduce(UInt64(0)) { $0 + $1.bytesOut } == 150
        }
        await h.engine.unpair(macId: h.mac.macId)
        XCTAssertEqual(h.store.trafficLedger().records.count, 3)
        let expected = BrokerTraffic(month: month, records: h.store.trafficLedger().records).recordedBytes
        let reopened = PhoneEngine(
            vault: h.vault, store: LocalStore(root: h.store.root), broker: h.broker.makeClient(), clock: h.clock,
            relay: h.relay, config: EngineConfig(
                deviceName: "Restored phone", appVersion: "1", bundleId: "com.example.app", pushEnv: "dev",
                allowPlainLoopback: false, assetDirectory: h.root.appendingPathComponent("restored-assets")
            )
        )
        await reopened.start()
        let restored = await reopened.snapshot()
        XCTAssertEqual(restored.brokerTraffic?.stats.brokerEstimateBytes, expected)
        XCTAssertGreaterThan(restored.traffic?.receivedBytes ?? 0, 0)
    }

    func testRejectedPublicationDoesNotIncreaseTheSentCounter() async throws {
        let h = Harness()
        h.vault.broker = BrokerSettings(host: "broker.test", port: 8883, wsPort: 8084,
                                       username: "u1", password: "pw", relayUrl: "")
        await h.engine.start()
        let before = await h.state().traffic?.sentBytes
        h.phone.failsPublishes = true
        let sent = await h.engine.publishPayload(topic: "ah/u1/test", payload: Data([1, 2, 3]), retain: false)
        XCTAssertFalse(sent)
        let after = await h.state()
        XCTAssertEqual(after.traffic?.sentBytes, before)
        XCTAssertTrue(after.brokerTraffic?.records.first { $0.kind == "phone" }?.uncertain == true)
    }

    func testLegacyMonthStaysPartialAndTheNextMonthKeepsTheObservationStart() async throws {
        let h = Harness()
        h.vault.broker = BrokerSettings(host: "broker.test", port: 8883, wsPort: 8084,
                                       username: "u1", password: "pw", relayUrl: "")
        let oldMonth = PhoneEngine.month(h.clock.now())
        h.store.saveTraffic(TrafficStats(month: oldMonth, sentBytes: 10))
        await h.engine.start()
        await h.engine.recordTraffic(inbound: true, bytes: 5, broker: "broker.test", month: oldMonth, announce: false)
        let old = await h.state().brokerTraffic?.records.first
        XCTAssertNil(old?.recordedFrom)
        XCTAssertEqual(old?.bytesOut, 10)
        await h.clock.advance(by: 35 * 24 * 3600)
        let newMonth = PhoneEngine.month(h.clock.now())
        await h.engine.recordTraffic(inbound: true, bytes: 7, broker: "broker.test", month: newMonth, announce: false)
        let current = await h.state().brokerTraffic?.records.first
        XCTAssertEqual(current?.recordedFrom, TrafficRecord.monthStart(newMonth))
        XCTAssertEqual(current?.bytesIn, 7)
        XCTAssertEqual(current?.bytesOut, 0)
    }

    func testPhoneForwardsUnionToAnotherMacAndStopsWhenNothingChanges() async throws {
        let h = Harness(trafficInterval: 60)
        h.mac.caps.trafficUsage = true
        await h.pair()
        let other = TestMac(broker: h.broker, user: "u1", clock: h.clock, macName: "Office")
        defer { other.stop() }
        other.caps.trafficUsage = true
        await other.start(password: "pw")
        await h.engine.startPairing(code: other.startPairing(relayUrl: "", password: "pw"))
        await eventually("second pairing") { other.sas != nil }
        await other.allow()
        await eventually("second pairing completes") {
            if case .done = await h.state().pairing?.stage { return true }
            return false
        }
        await h.engine.finishPairing()
        await eventually("both online") { await h.state().macs.filter { $0.link == .online }.count == 2 }
        let current = await h.state()
        let broker = TrafficRecord.brokerId(try XCTUnwrap(current.brokerHost))
        let month = PhoneEngine.month(h.clock.now())
        let a = TrafficRecord(broker: broker, month: month, macId: h.mac.macId, bytesOut: 100, updatedAt: h.clock.nowMs())
        let b = TrafficRecord(broker: broker, month: month, macId: other.macId, bytesOut: 50, updatedAt: h.clock.nowMs())
        await h.mac.sendDown(TrafficSync(records: [a]), to: h.phoneId)
        await other.sendDown(TrafficSync(records: [b]), to: h.phoneId)
        await eventually("union on phone") { await h.state().brokerTraffic?.records.filter { $0.kind == "mac" }.count == 2 }
        await h.pass(seconds: 65)
        // Each Mac gets the union: the records of the other one, which it has never sent itself.
        func forwarded(to mac: TestMac) throws -> Set<String> {
            Set(try mac.received(TrafficSync.type).flatMap { try $0.body(as: TrafficSync.self).records }.map(\.macId))
        }
        XCTAssertTrue(try forwarded(to: h.mac).contains(other.macId), "the Mac learns the other Mac's usage")
        XCTAssertTrue(try forwarded(to: other).contains(h.mac.macId), "the other Mac learns this Mac's usage")
        let sent = h.mac.count(TrafficSync.type) + other.count(TrafficSync.type)
        await h.pass(seconds: 120)
        XCTAssertEqual(h.mac.count(TrafficSync.type) + other.count(TrafficSync.type), sent)
    }
}

/// How often the phone sends its ledger to a Mac, and when it asks the Macs for theirs (docs/specs/ios-traffic.md).
final class EngineTrafficCadenceTests: XCTestCase {
    private func ledgerUpdates(_ mac: TestMac) throws -> [TrafficSync] {
        try mac.received(TrafficSync.type).map { try $0.body(as: TrafficSync.self) }
    }

    /// The phone leaves the app and comes back after `seconds`: a new connection and a new handshake with the Mac.
    private func newSession(_ h: Harness, awayFor seconds: TimeInterval = 0) async {
        let hellos = h.mac.count(Wire.T.hello)
        await h.engine.setForeground(false)
        if seconds > 0 { await h.clock.advance(by: seconds) }
        await h.engine.setForeground(true)
        await eventually("a new handshake") { h.mac.count(Wire.T.hello) == hellos + 1 }
        await eventually("the new session is up") { await h.state().macs.first?.link == .online }
    }

    /// A pending ledger whose slot comes while the link takes nothing: the update is due and does not go out. The timer of
    /// the pending ledger (every message in or out arms it) is what fires, at the end of the interval.
    private func failedUpdateAtTheEndOfTheInterval(_ h: Harness, interval: TimeInterval) async {
        await h.mac.sendDown(SlotState(rev: 99, active: true, autoActivation: false), to: h.phoneId)
        await h.pass(seconds: 1)
        h.phone.failsPublishes = true
        await h.clock.advance(by: interval)
        await eventually("the failed attempt") {
            await h.state().brokerTraffic?.records.first { $0.kind == "phone" }?.uncertain == true
        }
        h.phone.failsPublishes = false
    }

    func testTheFirstUpdateOfAProcessAsksTheMacToAnswerAtOnce() async throws {
        let h = Harness()
        h.mac.caps.trafficUsage = true
        await h.pair()
        await eventually("the first update") { h.mac.count(TrafficSync.type) == 1 }
        let first = try XCTUnwrap(ledgerUpdates(h.mac).first)
        XCTAssertTrue(first.want, "a phone that lost its counters must get them back in this round")
        XCTAssertTrue(first.records.contains { $0.kind == "phone" }, "the update carries this phone's own record")
        XCTAssertEqual(EngineConfig.defaultTrafficInterval, 30 * 60)
    }

    func testAHandshakeBringsTheLedgerOnlyWhenTheMacHasNotHadItForAWhile() async throws {
        let h = Harness(trafficInterval: 120)
        h.mac.caps.trafficUsage = true
        await h.pair()
        await eventually("the first update") { h.mac.count(TrafficSync.type) == 1 }

        // A session inside the interval leaves the ledger pending for its slot.
        await newSession(h)
        await h.pass(seconds: 10)
        XCTAssertEqual(h.mac.count(TrafficSync.type), 1, "a session inside the interval does not bring the ledger")
        await h.advance(until: { h.mac.count(TrafficSync.type) == 2 }, step: 10, limit: 150, "the update at the end of the interval")
        XCTAssertFalse(try ledgerUpdates(h.mac)[1].want, "only the first update of a process asks")

        // A phone that comes back after longer than the interval is sent the ledger with the handshake, and no more.
        await newSession(h, awayFor: 121)
        await eventually("the update that came with the handshake") { h.mac.count(TrafficSync.type) == 3 }
        await h.pass(seconds: 10)
        XCTAssertEqual(h.mac.count(TrafficSync.type), 3)
        XCTAssertFalse(try ledgerUpdates(h.mac)[2].want)
    }

    func testAnUpdateThatCouldNotGoOutIsTriedAgainInAMinute() async throws {
        let h = Harness(trafficInterval: 120)
        h.mac.caps.trafficUsage = true
        await h.pair()
        await eventually("the first update") { h.mac.count(TrafficSync.type) == 1 }
        await failedUpdateAtTheEndOfTheInterval(h, interval: 120)

        await h.pass(seconds: 50)
        XCTAssertEqual(h.mac.count(TrafficSync.type), 1, "the retry is not made before its minute")
        await h.advance(until: { h.mac.count(TrafficSync.type) == 2 }, step: 5, limit: 30, "the retry")
        await h.pass(seconds: 30)
        XCTAssertEqual(h.mac.count(TrafficSync.type), 2, "the interval does not bring a second one")
    }

    func testAnUpdateThatCouldNotGoOutDoesNotUseUpTheInterval() async throws {
        let h = Harness(trafficInterval: 120)
        h.mac.caps.trafficUsage = true
        await h.pair()
        await eventually("the first update") { h.mac.count(TrafficSync.type) == 1 }
        await failedUpdateAtTheEndOfTheInterval(h, interval: 120)

        // The Mac has still not had the ledger for longer than the interval: the next handshake brings it.
        await newSession(h)
        await eventually("the update that came with the handshake") { h.mac.count(TrafficSync.type) == 2 }
    }

    func testTheUsagePageAsksTheMacsForTheirRecordsAtMostOnceAMinute() async throws {
        let h = Harness(trafficInterval: 600)
        h.mac.caps.trafficUsage = true
        await h.pair()
        await eventually("the first update") { h.mac.count(TrafficSync.type) == 1 }

        // The first update asked already, so a page that opens right after does not ask again.
        await h.engine.refreshTraffic()
        await h.pass(seconds: 2)
        XCTAssertEqual(h.mac.count(TrafficSync.type), 1)

        await h.pass(seconds: 60)
        await h.engine.refreshTraffic()
        await eventually("the request") { h.mac.count(TrafficSync.type) == 2 }
        let ask = try ledgerUpdates(h.mac)[1]
        XCTAssertTrue(ask.want)
        XCTAssertTrue(ask.records.isEmpty, "a request sends nothing of this phone's ledger")

        await h.engine.refreshTraffic()
        await h.pass(seconds: 30)
        await h.engine.refreshTraffic()
        await h.pass(seconds: 1)
        XCTAssertEqual(h.mac.count(TrafficSync.type), 2, "asked again inside a minute")

        await h.pass(seconds: 31)
        await h.engine.refreshTraffic()
        await eventually("the next request") { h.mac.count(TrafficSync.type) == 3 }
    }

    func testAMacThatKeepsNoLedgerIsNotAsked() async throws {
        let h = Harness()
        await h.pair()
        await h.engine.refreshTraffic()
        await h.pass(seconds: 2)
        XCTAssertEqual(h.mac.count(TrafficSync.type), 0)
    }

    func testAPhoneInTheBackgroundAsksNobody() async throws {
        let h = Harness(trafficInterval: 600)
        h.mac.caps.trafficUsage = true
        await h.pair()
        await eventually("the first update") { h.mac.count(TrafficSync.type) == 1 }
        await h.pass(seconds: 61)
        await h.engine.setForeground(false)
        await h.engine.refreshTraffic()
        await h.pass(seconds: 2)
        XCTAssertEqual(h.mac.count(TrafficSync.type), 1)
    }
}
