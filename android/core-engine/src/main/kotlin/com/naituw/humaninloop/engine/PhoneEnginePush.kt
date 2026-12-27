package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.*
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

internal suspend fun PhoneEngine.acceptDelivery(id: String, delivery: PushDeliver) {
    val event = when (val result = pushInspector.acceptMqtt(id, delivery)) {
        is DecryptedPush -> {
            val rid = result.plain.rid
            if (result.kind == DecryptedPush.Kind.RESOLVED && rid != null) {
                EngineEvent.NotificationCancelled(id, rid)
            } else {
                EngineEvent.NotificationReceived(id, delivery)
            }
        }
        PushDecryptor.Failure.DUPLICATE, PushDecryptor.Failure.ALREADY_RESOLVED -> null
        else -> return
    }
    if (event != null) {
        if (onNotificationEvent?.invoke(event) == false) return
        store.recordPush(id, delivery.payload, delivery.collapseId, nowMs())
    }
    send(id, PushAck(delivery.eventId))
    if (event != null) emit(event)
}

private val PhoneEngine.registration: CachedPushRegistration?
    get() = broker?.let { vault.pushRegistration(it.relayUrl) }

private val PhoneEngine.activeFcm: CachedPushRegistration?
    get() = registration?.takeIf { it.provider == "fcm" && it.handle.isNotBlank() && it.expiresAtSec > nowMs() / 1000 }

internal fun PhoneEngine.restoredPushState(id: String): PushState? {
    if (id in pushDisabled) return null
    val generation = activeFcm?.verifiedByMac?.get(id) ?: return null
    return PushState("ok", "fcm", verified = true, regGeneration = generation.toULong())
}

internal suspend fun PhoneEngine.registerHandle(
    provider: String, handle: String, env: String, expiresAtSec: Long, tokenDigest: String, relayUrl: String,
) {
    require(provider == "fcm" && handle.length in 1..2048)
    val old = vault.pushRegistration(relayUrl)
    val same = old?.provider == provider && old.handle == handle && old.tokenDigest == tokenDigest && old.env == env
    val registration = CachedPushRegistration(
        normalizeRelayUrl(relayUrl), provider, tokenDigest, old?.tokenKind ?: "fcm_token", env, handle, expiresAtSec,
        if (same) old!!.verifiedByMac else emptyMap(),
    )
    vault.savePushRegistration(registration)
    if (registration.relayUrl != broker?.let { normalizeRelayUrl(it.relayUrl) }) return
    pushDisabled.clear()
    for (id in current.macs.keys) {
        if (!same) {
            sessions[id]?.registering = false
            stopProbe(id)
            updateMac(id) { it.copy(pushState = null, probeStatus = null) }
        }
        registerIfNeeded(id)
    }
}

internal suspend fun PhoneEngine.registerIfNeeded(id: String) {
    val mac = current.macs[id] ?: return
    val peer = sessions[id] ?: return
    if (!mac.online || !mac.caps.pushProbe || peer.registering) return
    if (id in store.preferences.pendingPushUnregisterMacIds) {
        sendUnregister(id)
        return
    }
    if (id in pushDisabled || !current.deliveryMode.fcm) return
    val reg = activeFcm ?: return
    // The gateway rotates the generation on every registration, even for an unchanged handle.
    val state = mac.pushState
    if (state?.provider == "fcm" && state.regGeneration != null && state.status != "gone") return
    if (id in reg.verifiedByMac || vault.pendingProbeAcks.any { it.macId == id }) return
    val request = PushRegister(reg.handle, reg.env, reg.expiresAtSec, provider = "fcm", verified = false)
    peer.registering = send(id, request) != null
}

private fun PhoneEngine.stopProbe(id: String) {
    probeTimers.remove(id)?.cancel()
    for (ack in vault.pendingProbeAcks.filter { it.macId == id }) vault.removePendingProbeAck(id, ack.probeNonce)
}

private suspend fun PhoneEngine.sendUnregister(id: String) {
    if (id in unregisterPackets.values) return
    val generation = current.macs[id]?.pushState?.regGeneration ?: registration?.verifiedByMac?.get(id)?.toULong()
    val packet = send(id, PushUnregister(generation)) ?: return
    unregisterPackets[packet] = id
}

internal fun PhoneEngine.clearPendingUnregister(id: String) {
    val prefs = store.preferences
    if (id in prefs.pendingPushUnregisterMacIds) {
        store.preferences = prefs.copy(pendingPushUnregisterMacIds = prefs.pendingPushUnregisterMacIds - id)
    }
}

internal suspend fun PhoneEngine.disablePush(macId: String?) {
    val reg = registration
    val ids = current.macs.keys.filter { macId == null || it == macId }
    val prefs = store.preferences
    store.preferences = prefs.copy(pendingPushUnregisterMacIds = prefs.pendingPushUnregisterMacIds + ids)
    pushDisabled.addAll(ids)
    for (id in ids) {
        val mac = current.macs.getValue(id)
        if (mac.online && mac.caps.pushProbe) sendUnregister(id)
        sessions[id]?.registering = false
        stopProbe(id)
        updateMac(id) { it.copy(pushState = null, probeStatus = null) }
    }
    if (reg != null) {
        if (macId == null) vault.removePushRegistration(reg.relayUrl)
        else vault.savePushRegistration(reg.copy(verifiedByMac = reg.verifiedByMac - macId))
    }
}

internal fun PhoneEngine.pushState(id: String, state: PushState) {
    val mac = current.macs[id] ?: return
    val peer = sessions[id] ?: return
    if (!mac.online || !mac.caps.pushProbe || id in pushDisabled) return
    val reg = registration
    val generation = state.regGeneration
    val last = mac.pushState?.regGeneration ?: reg?.verifiedByMac?.get(id)?.toULong()
    if (last != null && generation != null && generation < last) return
    if (state.status == "gone" || state.status == "missing") {
        if (reg != null) vault.savePushRegistration(reg.copy(verifiedByMac = reg.verifiedByMac - id))
        peer.registering = false
        stopProbe(id)
        updateMac(id) { it.copy(pushState = state.copy(verified = false, probeStatus = null), probeStatus = null) }
        return
    }
    if (generation != null && reg != null && state.provider == "fcm" && current.deliveryMode.fcm) {
        // Registration alone provides a probe target. Only a verified state survives as proof of delivery.
        val verified = if (state.verified == true) reg.verifiedByMac + (id to generation.toLong())
            else reg.verifiedByMac - id
        vault.savePushRegistration(reg.copy(verifiedByMac = verified))
        peer.registering = false
    }
    val status = when {
        state.verified == true -> "verified"
        state.probeStatus != null -> state.probeStatus
        mac.probeStatus == "verified" -> null
        else -> mac.probeStatus
    }
    if (status == "verified" || status == "failed") probeTimers.remove(id)?.cancel()
    updateMac(id) { it.copy(pushState = state, probeStatus = status) }
}

internal suspend fun PhoneEngine.probe(id: String, delaySecs: Int): String {
    val mac = current.macs.getValue(id)
    check(current.deliveryMode.fcm && mac.online && mac.caps.pushProbe && id !in pushDisabled &&
        mac.pushState?.status != "gone") { "FCM probe unavailable" }
    val generation = checkNotNull(mac.pushState?.regGeneration) {
        "Waiting for push registration"
    }
    val probe = PushProbe(randomMsgId(), generation, delaySecs.coerceIn(0, 60).toUInt())
    onProbeStarted?.invoke(id, probe)
    check(send(id, probe) != null) { "Mac offline" }
    updateMac(id) { it.copy(probeStatus = "scheduled") }
    probeTimers.remove(id)?.cancel()
    probeTimers[id] = scope.launch {
        delay(60_000)
        post {
            if (current.macs[id]?.probeStatus in setOf("scheduled", "sent", "accepted")) {
                updateMac(id) { it.copy(probeStatus = "timeout") }
            }
        }
    }
    return probe.probeNonce
}

internal suspend fun PhoneEngine.flushProbes() {
    for (ack in vault.pendingProbeAcks) {
        val mac = current.macs[ack.macId] ?: continue
        if (!mac.online || !mac.caps.pushProbe || ack in probePackets.values) continue
        if (nowMs() - ack.receivedAtMs >= 300_000) {
            vault.removePendingProbeAck(ack.macId, ack.probeNonce)
            continue
        }
        val packet = send(ack.macId, ack.toWire()) ?: continue
        // A lost MQTT connection before PUBACK leaves the receipt in the vault for the next session.
        probePackets[packet] = ack
        updateMac(ack.macId) { it.copy(probeStatus = "received") }
    }
}
