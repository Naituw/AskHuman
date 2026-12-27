package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.TrafficRecord
import com.naituw.humaninloop.protocol.TrafficUsage
import com.naituw.humaninloop.store.TrafficLedger
import com.naituw.humaninloop.store.TrafficReminder
import com.naituw.humaninloop.transport.MqttTraffic
import java.time.Instant
import java.time.YearMonth
import java.time.ZoneOffset

private fun String.brokerId() = trim().trim('.').lowercase()
private fun PhoneEngine.month() = YearMonth.from(Instant.ofEpochMilli(nowMs()).atOffset(ZoneOffset.UTC)).toString()

internal fun PhoneEngine.updateTrafficReminder() {
    val id = broker?.host?.brokerId() ?: return
    val bytes = current.trafficLedger.recordedBytes(id, month())
    current = current.copy(trafficReminder = TrafficReminder.due(bytes, store.preferences.trafficReminderStep))
}

private fun PhoneEngine.saveTraffic(ledger: TrafficLedger) {
    if (ledger == current.trafficLedger) return
    store.saveTrafficLedger(ledger)
    current = current.copy(trafficLedger = ledger)
    updateTrafficReminder()
}

internal fun PhoneEngine.recordTraffic(host: String, delta: MqttTraffic) {
    val broker = host.brokerId()
    if (this.broker?.host?.brokerId() != broker) return
    val month = month()
    val now = nowMs()
    val ledger = current.trafficLedger
    val old = ledger.records(broker, month).find { it.macId == vault.phoneId && it.deviceKind == "phone" }
    val own = TrafficRecord(
        broker, month, vault.phoneId,
        (old?.bytesIn ?: 0uL) + delta.bytesIn.toULong(), (old?.bytesOut ?: 0uL) + delta.bytesOut.toULong(),
        (old?.msgsIn ?: 0uL) + delta.msgsIn.toULong(), (old?.msgsOut ?: 0uL) + delta.msgsOut.toULong(),
        now, deviceKind = "phone", recordedFrom = old?.recordedFrom ?: now, macName = phoneName,
    )
    saveTraffic(ledger.merge(listOf(own), broker, month).copy(localPhoneId = vault.phoneId))
}

internal suspend fun PhoneEngine.mergeTraffic(id: String, usage: TrafficUsage) {
    val ledger = current.trafficLedger.merge(usage.records, broker!!.host.brokerId(), month())
    saveTraffic(ledger.copy(syncedAt = ledger.syncedAt + (id to nowMs())))
    if (usage.want) sendTraffic(id, want = false)
}

internal suspend fun PhoneEngine.sendTraffic(id: String, want: Boolean) {
    val records = current.trafficLedger.records(broker!!.host.brokerId(), month())
    send(id, TrafficUsage(records, want))
}
