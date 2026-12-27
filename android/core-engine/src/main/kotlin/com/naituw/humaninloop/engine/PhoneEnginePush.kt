package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.*
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

internal suspend fun PhoneEngine.acceptDelivery(id: String, delivery: PushDeliver) {
    // Share the entire decision, tray mutation and commit with encrypted push ingress.
    val event = synchronized(notificationLock) {
        when (val result = pushInspector.acceptMqtt(id, delivery)) {
            is DecryptedPush -> {
                val rid = result.plain.rid
                val change = if (result.kind == DecryptedPush.Kind.RESOLVED && rid != null) {
                    EngineEvent.NotificationCancelled(id, rid)
                } else {
                    EngineEvent.NotificationReceived(id, delivery)
                }
                if (onNotificationEvent?.invoke(change) == false) return
                store.recordPush(id, delivery.payload, delivery.collapseId, nowMs())
                change
            }
            PushDecryptor.Failure.DUPLICATE, PushDecryptor.Failure.ALREADY_RESOLVED -> null
            else -> return
        }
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
    val reg = activeFcm ?: return null
    if (!reg.isMacVerifiedLive(id, nowMs() / 1000)) return null
    val generation = reg.verifiedByMac[id] ?: return null
    return PushState("ok", "fcm", verified = true, regGeneration = generation.toULong())
}

internal suspend fun PhoneEngine.registerHandle(
    provider: String, handle: String, env: String, expiresAtSec: Long, tokenDigest: String, relayUrl: String,
    force: Boolean = false, targetMacId: String? = null,
) {
    // A relay request started before a mode change may complete after unregister.
    if (started && !current.deliveryMode.fcm) return
    require(provider == "fcm" && handle.length in 1..2048)
    val nowSec = nowMs() / 1000
    val old = vault.pushRegistration(relayUrl)
    val active = old?.takeIf { it.matchesFcmToken(env, tokenDigest, nowSec) }
    // Avoid silently replacing a live verified handle during background checks; allow explicit user refresh.
    if (!force && active != null && active.handle != handle && active.verifiedByMac.isNotEmpty()) return
    // Relay handles are stateless per-mint tokens: refreshing one Mac keeps other Macs' still-valid verified handles live.
    val scopedRefresh = force && targetMacId != null && active != null
    val preservedVerified = when {
        scopedRefresh -> active!!.verifiedByMac.filterKeys { it != targetMacId && active.isMacVerifiedLive(it, nowSec) }
        !force && active?.handle == handle -> active.verifiedByMac.filterKeys { active.isMacVerifiedLive(it, nowSec) }
        else -> emptyMap()
    }
    val preservedExpiry = when {
        scopedRefresh -> preservedVerified.keys.associateWith { active!!.expiresAtForMac(it) }
        !force && active?.handle == handle -> preservedVerified.keys.associateWith { active.expiresAtForMac(it) }
        else -> emptyMap()
    }
    val registration = CachedPushRegistration(
        normalizeRelayUrl(relayUrl), provider, tokenDigest, old?.tokenKind ?: "fcm_token", env, handle, expiresAtSec,
        preservedVerified, preservedExpiry,
    )
    vault.savePushRegistration(registration)
    if (registration.relayUrl != broker?.let { normalizeRelayUrl(it.relayUrl) }) return
    if (scopedRefresh) {
        pushDisabled.remove(targetMacId)
    } else {
        pushDisabled.clear()
    }
    val targets = if (scopedRefresh) listOfNotNull(targetMacId?.takeIf { it in current.macs }) else current.macs.keys
    val resetExisting = force || active?.handle != handle
    for (id in targets) {
        if (resetExisting) {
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
    val nowSec = nowMs() / 1000
    val macExpired = id in reg.verifiedByMac && !reg.isMacVerifiedLive(id, nowSec)
    if (macExpired) {
        vault.savePushRegistration(
            reg.copy(verifiedByMac = reg.verifiedByMac - id, verifiedExpiryByMac = reg.verifiedExpiryByMac - id),
        )
        stopProbe(id)
        updateMac(id) { it.copy(pushState = null, probeStatus = null) }
    } else {
        // The gateway rotates the generation on every registration, even for an unchanged handle.
        val state = mac.pushState
        if (state?.provider == "fcm" && state.regGeneration != null && state.status != "gone") return
        if (reg.isMacVerifiedLive(id, nowSec) || vault.pendingProbeAcks.any { it.macId == id }) return
    }
    val request = PushRegister(reg.handle, reg.env, reg.expiresAtSec, provider = "fcm", verified = false)
    peer.registering = send(id, request) != null
}

private val waitingPhases = setOf("scheduled", "sent", "accepted", "received")

internal class ProbeWindow(
    val generation: ULong,
    val nonce: String,
    val deadlineMs: Long,
    var ackSent: Boolean = false,
) {
    var timer: Job? = null
}

private fun PhoneEngine.expireProbe(id: String) {
    if (current.macs[id]?.probeStatus in waitingPhases) {
        updateMac(id) { it.copy(probeStatus = "timeout") }
    }
}

private fun PhoneEngine.trackProbe(id: String, window: ProbeWindow) {
    probeWindows.put(id, window)?.timer?.cancel()
    window.timer = scope.launch {
        delay(window.deadlineMs - nowMs())
        post { if (probeWindows[id] === window) expireProbe(id) }
    }
}

internal fun PhoneEngine.stopProbe(id: String) {
    probeWindows.remove(id)?.timer?.cancel()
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
    if (macId == null) {
        // All relay handles backed by this installation's Firebase token become unusable.
        for (cached in vault.pushRegistrations.values) {
            if (cached.provider == "fcm") vault.removePushRegistration(cached.relayUrl)
        }
    } else if (reg != null) {
        vault.savePushRegistration(reg.copy(verifiedByMac = reg.verifiedByMac - macId))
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
        if (reg != null) vault.savePushRegistration(
            reg.copy(verifiedByMac = reg.verifiedByMac - id, verifiedExpiryByMac = reg.verifiedExpiryByMac - id),
        )
        peer.registering = false
        stopProbe(id)
        updateMac(id) { it.copy(pushState = state.copy(verified = false, probeStatus = null), probeStatus = null) }
        return
    }
    val window = probeWindows[id]
    val activeWindow = window?.takeIf { generation == null || generation == it.generation }
    if (generation != null && window != null && generation != window.generation) stopProbe(id)
    if (state.probeStatus in waitingPhases) {
        if (activeWindow == null) {
            if (state.verified != true) return
        } else if (mac.probeStatus == "timeout" || nowMs() >= activeWindow.deadlineMs) {
            updateMac(id) { it.copy(probeStatus = "timeout") }
            return
        }
    }
    if (generation != null && reg != null && state.provider == "fcm" && current.deliveryMode.fcm) {
        // Registration alone provides a probe target. Only a verified state survives as proof of delivery.
        val verified = if (state.verified == true) reg.verifiedByMac + (id to generation.toLong())
            else reg.verifiedByMac - id
        val expiry = if (state.verified == true) reg.verifiedExpiryByMac + (id to reg.expiresAtForMac(id))
            else reg.verifiedExpiryByMac - id
        vault.savePushRegistration(reg.copy(verifiedByMac = verified, verifiedExpiryByMac = expiry))
        peer.registering = false
    }
    val newlyVerified = state.verified == true && mac.pushState?.verified != true
    // When MQTT delivers the device ACK before the relay HTTP response, the gateway emits verified=true with probeStatus="accepted".
    val ackedRepeat = activeWindow != null && state.verified == true &&
        state.probeStatus == "accepted" && (mac.probeStatus == "received" || activeWindow.ackSent)
    val status = when {
        state.probeStatus == "failed" -> "failed"
        newlyVerified || ackedRepeat -> "verified"
        activeWindow != null && activeWindow.ackSent && state.probeStatus == "sent" -> "received"
        activeWindow != null && state.probeStatus in waitingPhases -> state.probeStatus
        activeWindow != null && state.probeStatus == null && state.verified == true -> {
            if (mac.probeStatus == "timeout" || nowMs() >= activeWindow.deadlineMs) "timeout" else "verified"
        }
        state.verified == true && activeWindow == null -> "verified"
        state.probeStatus != null -> state.probeStatus
        generation != last || mac.probeStatus == "verified" -> null
        else -> mac.probeStatus
    }
    if (status == "verified" || status == "failed") probeWindows.remove(id)?.timer?.cancel()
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
    val deadline = nowMs() + 60_000
    onProbeStarted?.invoke(id, probe)
    check(send(id, probe) != null) { COMPUTER_OFFLINE }
    updateMac(id) { it.copy(probeStatus = "scheduled") }
    trackProbe(id, ProbeWindow(generation, probe.probeNonce, deadline))
    return probe.probeNonce
}

internal suspend fun PhoneEngine.flushProbes() {
    // Android can suspend coroutine timers during sleep. Recheck wall time on foreground and hello.
    for ((id, window) in probeWindows) if (nowMs() >= window.deadlineMs) expireProbe(id)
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
        // The gateway accepts receipts for five minutes, even after the shorter UI deadline.
        val window = probeWindows[ack.macId] ?: ProbeWindow(
            ack.regGeneration.toULong(), ack.probeNonce, ack.deadlineMs ?: (ack.receivedAtMs + 60_000),
        ).also { trackProbe(ack.macId, it) }
        if (window.nonce != ack.probeNonce || window.generation != ack.regGeneration.toULong()) continue
        window.ackSent = true
        val expired = mac.probeStatus == "timeout" || nowMs() >= window.deadlineMs
        updateMac(ack.macId) { it.copy(probeStatus = if (expired) "timeout" else "received") }
    }
}
