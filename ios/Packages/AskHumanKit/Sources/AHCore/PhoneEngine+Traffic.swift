import Foundation
import AHProtocol
import AHStore

extension PhoneEngine {
    func loadPhoneTraffic() {
        let broker = activeSettings.map { TrafficRecord.brokerId($0.host) }
        let month = Self.month(clock.now())
        if traffic == nil || trafficBroker != broker || traffic?.month != month {
            trafficBroker = broker
            traffic = store.traffic(month: month, broker: broker, phoneId: vault.phoneId())
        }
    }

    func brokerTraffic() -> BrokerTraffic? {
        guard let settings = activeSettings else { return nil }
        let month = Self.month(clock.now())
        let records = trafficLedger.records(broker: TrafficRecord.brokerId(settings.host), month: month)
        return records.isEmpty ? nil : BrokerTraffic(month: month, records: records, syncedAt: trafficLedger.syncedAt ?? [:])
    }

    func onTrafficSync(_ macId: String, _ sync: TrafficSync) {
        guard !isDirectMac(macId), let mac = macs[macId], mac.sync.isHandshaken, mac.caps?.trafficUsage == true,
              let settings = activeSettings else { return }
        let broker = TrafficRecord.brokerId(settings.host)
        let month = Self.month(clock.now())
        let changed = trafficLedger.merge(sync.records, broker: broker, month: month)
        var syncedAt = trafficLedger.syncedAt ?? [:]
        for record in sync.records where record.broker == broker && record.month == month && Bytes.isValidId(record.macId) {
            syncedAt[record.key] = clock.nowMs()
        }
        trafficLedger.syncedAt = syncedAt
        trafficLedgerDirty = true
        flushTrafficLedgerToDisk()
        if let own = trafficLedger.records(broker: broker, month: month).first(where: { $0.kind == "phone" && $0.macId == vault.phoneId() }) {
            cachePhoneTraffic(own)
        }
        if changed {
            for (id, peer) in macs where id != macId && peer.record.direct == nil && peer.caps?.trafficUsage == true {
                trafficPending.insert(id)
                scheduleTraffic(id)
            }
        }
    }

    /// How long after a send that did not go out the next try is made. The interval is far too long for that.
    static let trafficRetryDelay: TimeInterval = 60
    /// The least time between two requests for a Mac's records (`refreshTraffic`).
    static let trafficAskInterval: TimeInterval = 60
    /// Coalesce per-packet traffic ledger disk writes onto a 30s cadence (flushed eagerly on background/unpair/sync).
    static let trafficLedgerSaveDelay: TimeInterval = 30

    func flushTrafficLedgerToDisk() {
        cancelTimer("traffic.ledger.save")
        guard trafficLedgerDirty else { return }
        let saved = store.saveTrafficLedger(trafficLedger)
        trafficStorageIssue = !saved
        if saved {
            trafficLedgerDirty = false
        } else {
            let phoneId = vault.phoneId()
            for index in trafficLedger.records.indices where trafficLedger.records[index].kind == "phone" && trafficLedger.records[index].macId == phoneId {
                trafficLedger.records[index].uncertain = true
            }
            store.setTrafficLedgerInMemory(trafficLedger)
        }
    }

    private func scheduleTrafficLedgerSave() {
        trafficLedgerDirty = true
        if departing { return }
        if !foreground && !hasBackgroundLeases {
            // Never arm a 30s timer after departure; persist immediately instead.
            flushTrafficLedgerToDisk()
            return
        }
        guard timers["traffic.ledger.save"] == nil else { return }
        after("traffic.ledger.save", Self.trafficLedgerSaveDelay) { engine in
            await engine.flushTrafficLedgerToDisk()
        }
    }

    func scheduleTraffic(_ macId: String) {
        guard timers["traffic." + macId] == nil, !trafficInFlight.contains(macId) else { return }
        let delay = max(0, config.trafficInterval - clock.now().timeIntervalSince(trafficSentAt[macId] ?? .distantPast))
        after("traffic." + macId, delay) { engine in await engine.flushTraffic(macId) }
    }

    /// Whether this Mac has not been sent the ledger for `trafficInterval` (or at all, since the process started).
    func trafficDue(_ macId: String) -> Bool {
        guard let sentAt = trafficSentAt[macId] else { return true }
        return clock.now().timeIntervalSince(sentAt) >= config.trafficInterval
    }

    func nextTrafficFlushToken(_ macId: String) -> UInt64 {
        let token = (trafficFlushToken[macId] ?? 0) &+ 1
        trafficFlushToken[macId] = token
        return token
    }

    func flushTraffic(_ macId: String, expectedToken: UInt64? = nil) async {
        let token: UInt64
        if let expectedToken {
            guard trafficFlushToken[macId] == expectedToken else { return }
            token = expectedToken
        } else {
            token = nextTrafficFlushToken(macId)
        }
        defer {
            if trafficFlushToken[macId] == token {
                trafficInFlight.remove(macId)
                // Re-arm pending records that arrived while this flush awaited PUBACK.
                if foreground, trafficPending.contains(macId), timers["traffic." + macId] == nil,
                   let mac = macs[macId], mac.sync.isHandshaken, mac.caps?.trafficUsage == true {
                    scheduleTraffic(macId)
                }
            }
        }
        cancelTimer("traffic." + macId)
        guard foreground, trafficPending.contains(macId), let mac = macs[macId],
              mac.sync.isHandshaken, mac.caps?.trafficUsage == true, let settings = activeSettings else { return }
        trafficInFlight.insert(macId)
        trafficPending.remove(macId)
        // The first update a Mac gets from this process asks it to answer at once. A phone that lost its counters (it was
        // reinstalled, or restored from an old backup) gets the Mac's copy of them back in this round, and not when the
        // Mac's interval is over; every later update of the process leaves the Mac to its own schedule.
        let asks = trafficSentAt[macId] == nil
        let records = trafficLedger.records(broker: TrafficRecord.brokerId(settings.host), month: Self.month(clock.now())).map { record in
            if record.kind == "phone", record.macId == vault.phoneId() {
                return announcedPhoneTraffic[record.key] ?? record
            }
            return record
        }
        var batches = stride(from: 0, to: records.count, by: 128).map { Array(records[$0..<min($0 + 128, records.count)]) }
        if batches.isEmpty, asks { batches = [[]] }
        for (index, batch) in batches.enumerated() {
            guard trafficFlushToken[macId] == token else { return }
            if !(await send(TrafficSync(records: batch, want: asks && index == batches.count - 1), to: macId)) {
                // Only roll back state if this flush is still the active owner for this connection.
                guard trafficFlushToken[macId] == token else { return }
                trafficPending.insert(macId)
                after("traffic." + macId, Self.trafficRetryDelay) { engine in await engine.flushTraffic(macId) }
                return
            }
        }
        // Advance the sent timestamp only after the active generation acknowledged every batch.
        guard trafficFlushToken[macId] == token else { return }
        trafficSentAt[macId] = clock.now()
        // The Mac has been asked: a usage page that opens right after need not ask again.
        if asks { trafficAskedAt[macId] = clock.now() }
    }

    /// Asks every Mac that keeps the ledger for its records now (`TrafficSync.want`), except those asked less than a
    /// minute ago: the usage page is open. What this phone itself sends, and when, is not touched.
    public func refreshTraffic() async {
        guard foreground else { return }
        for (id, mac) in macs.sorted(by: { $0.key < $1.key }) where mac.record.direct == nil && mac.sync.isHandshaken && mac.caps?.trafficUsage == true {
            if let asked = trafficAskedAt[id], clock.now().timeIntervalSince(asked) < Self.trafficAskInterval { continue }
            trafficAskedAt[id] = clock.now()
            _ = await send(TrafficSync(records: [], want: true), to: id)
        }
    }

    /// Counts a publication only after the broker acknowledged it. Failures keep the history partial.
    func publishPayload(topic: String, payload: Data, retain: Bool, announce: Bool = true) async -> Bool {
        guard let settings = activeSettings else { return false }
        let brokerId = TrafficRecord.brokerId(settings.host)
        let month = Self.month(clock.now())
        let sent = await broker.publish(topic: topic, payload: payload, retain: retain)
        if sent {
            recordTraffic(inbound: false, bytes: payload.count, broker: brokerId, month: month, announce: announce)
        } else {
            recordTraffic(inbound: false, bytes: 0, broker: brokerId, month: month, announce: true, uncertain: true)
        }
        return sent
    }

    func recordTraffic(inbound: Bool, bytes: Int, broker: String, month: String, announce: Bool, uncertain: Bool = false) {
        let phoneId = vault.phoneId()
        var observedSince = trafficLedger.observedSince ?? [:]
        let previousStart = observedSince[broker] ?? trafficLedger.records.filter {
            $0.broker == broker && $0.kind == "phone" && $0.macId == phoneId
        }.compactMap(\.recordedFrom).min() ?? clock.nowMs()
        observedSince[broker] = previousStart
        trafficLedger.observedSince = observedSince
        var own: TrafficRecord
        if let saved = trafficLedger.records(broker: broker, month: month).first(where: { $0.kind == "phone" && $0.macId == phoneId }) {
            own = saved
        } else {
            let legacy = store.traffic(month: month, broker: broker, phoneId: vault.phoneId())
            let hasLegacy = legacy.sentBytes > 0 || legacy.receivedBytes > 0
            own = TrafficRecord(
                broker: broker, month: month, macId: phoneId,
                bytesIn: legacy.receivedBytes, bytesOut: legacy.sentBytes,
                msgsIn: legacy.receivedMessages, msgsOut: legacy.sentMessages,
                updatedAt: clock.nowMs(), macName: config.deviceName, deviceKind: "phone",
                recordedFrom: hasLegacy ? nil : max(previousStart, TrafficRecord.monthStart(month) ?? clock.nowMs())
            )
        }
        if bytes > 0 || !uncertain {
            if inbound {
                own.bytesIn = BrokerTraffic.add(own.bytesIn, UInt64(bytes))
                own.msgsIn = BrokerTraffic.add(own.msgsIn, 1)
            } else {
                own.bytesOut = BrokerTraffic.add(own.bytesOut, UInt64(bytes))
                own.msgsOut = BrokerTraffic.add(own.msgsOut, 1)
            }
        }
        own.uncertain = own.uncertain || uncertain || macs.values.contains { $0.record.direct == nil && !($0.caps ?? $0.record.caps).trafficUsage }
        own.updatedAt = clock.nowMs()
        own.macName = config.deviceName
        trafficLedger.merge([own], broker: broker, month: month)
        trafficLedger.localPhoneId = phoneId
        store.setTrafficLedgerInMemory(trafficLedger)
        scheduleTrafficLedgerSave()
        cachePhoneTraffic(own)
        if announce { announcePhoneTraffic() }
    }

    private func cachePhoneTraffic(_ record: TrafficRecord) {
        guard activeSettings.map({ TrafficRecord.brokerId($0.host) }) == record.broker,
              Self.month(clock.now()) == record.month else { return }
        trafficBroker = record.broker
        traffic = TrafficStats(month: record.month, sentBytes: record.bytesOut, receivedBytes: record.bytesIn,
                               sentMessages: record.msgsOut, receivedMessages: record.msgsIn)
    }

    func announcePhoneTraffic() {
        guard let summary = brokerTraffic(), let own = summary.records.first(where: { $0.kind == "phone" && $0.macId == vault.phoneId() }) else { return }
        announcedPhoneTraffic[own.key] = own
        for (id, mac) in macs where mac.record.direct == nil && mac.caps?.trafficUsage == true {
            trafficPending.insert(id)
            scheduleTraffic(id)
        }
    }
}
