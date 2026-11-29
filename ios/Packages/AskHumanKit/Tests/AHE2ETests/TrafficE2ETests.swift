import XCTest
import AHProtocol
import AHStore
import AHCore

final class TrafficE2ETests: E2ECase {
    /// Short, so that what the phone forwards from one Mac to the other does not wait half an hour for its slot.
    override var trafficInterval: TimeInterval { 2 }

    func testTwoRealDaemonsExchangeTheirLedgerThroughThePhone() async throws {
        try await pair()
        let other = try await MacInstance(environment: environment, broker: broker, macName: "Office Mac")
        addTeardownBlock { await other.stop() }
        await phone.engine.finishPairing()
        await phone.engine.startPairing(code: try await other.startPairing())
        await eventually("second Mac pairing request") {
            let pairing = (try? await other.status())?["pairing"] as? [String: Any]
            return pairing?["stage"] as? String == "pending"
        }
        _ = try await other.cli(["channel", "ios", "allow"])
        await eventually("second pairing finishes") {
            if case .done = await self.phone.state().pairing?.stage { return true }
            return false
        }
        await phone.engine.finishPairing()
        await eventually("both Mac counters on phone") { await self.phone.state().brokerTraffic?.records.count == 3 }
        // No new session is forced: each Mac was handed what the phone had when it was first sent the ledger, and the
        // phone forwards what it learned later to the other Mac at the next slot of that Mac.
        let macIds = Set(phone.vault.pairings().map(\.macId))
        XCTAssertEqual(macIds.count, 2)
        let firstMac = try XCTUnwrap(mac)
        await eventually("both daemons hold the union") {
            for instance in [firstMac, other] {
                let records = (try? await instance.status())?["usageRecords"] as? [[String: Any]]
                let owners = Set((records ?? []).compactMap { $0["macId"] as? String })
                guard records?.count == 3, macIds.isSubset(of: owners) else { return false }
            }
            return true
        }
        for instance in [firstMac, other] {
            let status = try await instance.status()
            let counters = try XCTUnwrap(status["traffic"] as? [String: Any])
            let confirmed = try XCTUnwrap(counters["bytesOut"] as? NSNumber)
            XCTAssertGreaterThan(confirmed.uint64Value, 0)
        }
        let current = await phone.state()
        XCTAssertGreaterThan(current.traffic?.sentBytes ?? 0, 0)
        XCTAssertFalse(current.brokerTraffic?.hasCompleteHistory ?? true)
        let before = current.brokerTraffic?.records.count
        let paired = try XCTUnwrap(phone.vault.pairings().first)
        await phone.engine.unpair(macId: paired.macId)
        XCTAssertEqual(before, 3)
        let after = await phone.state().brokerTraffic?.records.count
        XCTAssertEqual(after, 3)
    }

    /// A phone that has lost its counters (a reinstall, a restored backup) is paired still, and the Mac handed its ledger
    /// over with the last handshake and does not again within half an hour. The first update of the new process asks
    /// for it (`TrafficSync.want`), and the Mac answers at once.
    func testAPhoneThatLostItsLedgerIsGivenTheMacsAtOnce() async throws {
        try await pair()
        let old = try XCTUnwrap(phone)
        let macId = try unwrap(await old.state().macs.first?.id)
        await eventually("the Mac's counters on the phone") {
            await old.state().brokerTraffic?.records.contains { $0.macId == macId } == true
        }
        await eventually("this phone's counters on the Mac") {
            let records = (try? await self.mac.status())?["usageRecords"] as? [[String: Any]]
            return records?.contains { $0["deviceKind"] as? String == "phone" } == true
        }
        await old.engine.setForeground(false)
        await eventually("the phone to leave") {
            let phones = (try? await self.mac.jsonArray(["channel", "ios", "devices", "--json"])) ?? []
            return phones.first?["online"] as? Bool == false
        }

        // The pairing is in the Keychain (the secrets), the counters were in files that are gone.
        phone = E2EPhone(secrets: old.secrets, trafficInterval: trafficInterval)
        await phone.engine.start()
        await phone.engine.setForeground(true)
        await eventually("the pairing to be back online") { await self.phone.state().macs.first?.link == .online }
        await eventually("the Mac's counters, asked for at once") {
            await self.phone.state().brokerTraffic?.records.contains { $0.macId == macId } == true
        }
        withExtendedLifetime(old) {}
    }
}
