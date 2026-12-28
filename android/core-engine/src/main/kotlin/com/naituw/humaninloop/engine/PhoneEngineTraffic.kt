package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.TrafficRecord
import com.naituw.humaninloop.protocol.TrafficUsage
import com.naituw.humaninloop.store.TrafficLedger
import com.naituw.humaninloop.store.TrafficReminder
import com.naituw.humaninloop.transport.MqttTraffic
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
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

private fun PhoneEngine.updateTraffic(ledger: TrafficLedger, bytes: Long = 0) {
    if (ledger == current.trafficLedger) return
    current = current.copy(trafficLedger = ledger)
    updateTrafficReminder()
    unflushedBytes += bytes
    if (trafficCheckpoint == null) {
        trafficCheckpoint = scope.launch {
            delay(15_000)
            post { flushTraffic() }
        }
    }
    if (unflushedBytes >= 256 * 1024) flushTraffic()
}

internal fun PhoneEngine.flushTraffic() {
    val checkpoint = trafficCheckpoint ?: return
    checkpoint.cancel()
    trafficCheckpoint = null
    store.saveTrafficLedger(current.trafficLedger)
    unflushedBytes = 0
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
    updateTraffic(ledger.merge(listOf(own), broker, month).copy(localPhoneId = vault.phoneId),
        delta.bytesIn + delta.bytesOut)
}

internal suspend fun PhoneEngine.mergeTraffic(id: String, usage: TrafficUsage) {
    val host = broker?.host?.brokerId() ?: return
    val ledger = current.trafficLedger.merge(usage.records, host, month())
    updateTraffic(ledger.copy(syncedAt = ledger.syncedAt + (id to nowMs())))
    if (usage.want) sendTraffic(id, want = false)
}

internal suspend fun PhoneEngine.sendTraffic(id: String, want: Boolean) {
    val host = broker?.host?.brokerId() ?: return
    val records = current.trafficLedger.records(host, month())
    send(id, TrafficUsage(records, want))
}
