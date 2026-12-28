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
    val rid = delivery.payload.rid
    if (current.foreground && delivery.payload.k != "resolved" && rid != null && RequestKey(id, rid) !in requests) {
        handleCheckLink(id)
    }
}

private fun PhoneEngine.relayUrlFor(macId: String): String =
    vault.pairing(macId)?.effectiveRelayUrl(broker?.relayUrl) ?: broker?.relayUrl.orEmpty()

private fun PhoneEngine.fcmRegistrationFor(macId: String): CachedPushRegistration? =
    relayUrlFor(macId).takeIf { it.isNotBlank() }?.let { vault.pushRegistration(it) }

private val PhoneEngine.unifiedPushRegistration: CachedPushRegistration?
    get() = vault.pushRegistration(UNIFIED_PUSH_VAULT_KEY)

private fun PhoneEngine.registrationFor(macId: String, provider: String? = null): CachedPushRegistration? = when (provider) {
    "unifiedpush" -> unifiedPushRegistration
    "fcm" -> fcmRegistrationFor(macId)
    else -> if (current.deliveryMode.unifiedPush) unifiedPushRegistration else fcmRegistrationFor(macId)
}

private fun PhoneEngine.activeFcmFor(macId: String): CachedPushRegistration? =
    fcmRegistrationFor(macId)?.takeIf { it.provider == "fcm" && it.handle.isNotBlank() && it.expiresAtSec > nowMs() / 1000 }

private val PhoneEngine.activeUnifiedPush: CachedPushRegistration?
    get() = unifiedPushRegistration?.takeIf {
        it.provider == "unifiedpush" && it.handle.isNotBlank() &&
            !it.p256dh.isNullOrBlank() && !it.auth.isNullOrBlank() &&
            it.expiresAtSec > nowMs() / 1000
    }

private fun PhoneEngine.activeExternalRegistration(macId: String): CachedPushRegistration? = when {
    current.deliveryMode.unifiedPush -> activeUnifiedPush
    current.deliveryMode.fcm -> activeFcmFor(macId)
    else -> null
}

private fun MacRuntimeState.supportsExternalProvider(provider: String): Boolean = when (provider) {
    "unifiedpush" -> caps.pushProbe && caps.unifiedPush
    "fcm" -> caps.pushProbe
    else -> false
}

internal fun PhoneEngine.restoredPushState(id: String): PushState? {
    if (id in pushDisabled) return null
    val reg = when {
        store.preferences.deliveryMode.unifiedPush -> activeUnifiedPush
        store.preferences.deliveryMode.fcm -> activeFcmFor(id)
        else -> null
    } ?: return null
    if (!reg.isMacVerifiedLive(id, nowMs() / 1000)) return null
    val generation = reg.verifiedByMac[id] ?: return null
    return PushState("ok", reg.provider, verified = true, regGeneration = generation.toULong())
}

internal suspend fun PhoneEngine.registerHandle(
    provider: String, handle: String, env: String, expiresAtSec: Long, tokenDigest: String, relayUrl: String,
    force: Boolean = false, targetMacId: String? = null,
    p256dh: String? = null, auth: String? = null,
) {
    val isUnified = provider == "unifiedpush"
    require((provider == "fcm" || isUnified) && handle.length in 1..2048)
    if (isUnified) {
        require(!p256dh.isNullOrBlank() && !auth.isNullOrBlank()) { "UnifiedPush requires p256dh and auth" }
    }
    // A registration started before a mode change may complete after unregister.
    if (started && ((isUnified && !current.deliveryMode.unifiedPush) || (!isUnified && !current.deliveryMode.fcm))) return

    val storageKey = if (isUnified) UNIFIED_PUSH_VAULT_KEY else normalizeRelayUrl(relayUrl)
    val nowSec = nowMs() / 1000
    val old = vault.pushRegistration(storageKey)
    val active = old?.takeIf {
        if (isUnified) it.matchesUnifiedPush(handle, p256dh!!, auth!!, nowSec)
        else it.matchesFcmToken(env, tokenDigest, nowSec)
    }
    // Avoid silently replacing a live verified handle during background checks; allow explicit user refresh.
    if (!force && active != null && active.handle != handle && active.verifiedByMac.isNotEmpty()) return
    // Refreshing one Mac keeps other Macs' still-valid verified handles live.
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
    val tokenKind = if (isUnified) "unifiedpush_endpoint" else (old?.tokenKind ?: "fcm_token")
    val registration = CachedPushRegistration(
        storageKey, provider, tokenDigest, tokenKind, env, handle, expiresAtSec,
        preservedVerified, preservedExpiry,
        p256dh = if (isUnified) p256dh else null,
        auth = if (isUnified) auth else null,
    )
    vault.savePushRegistration(registration)
    val matchingIds = if (isUnified) {
        current.macs.keys.toList()
    } else {
        current.macs.keys.filter { id ->
            val macRelay = relayUrlFor(id)
            macRelay.isNotBlank() && normalizeRelayUrl(macRelay) == registration.relayUrl
        }
    }
    if (matchingIds.isEmpty()) return
    val targets = if (scopedRefresh) listOfNotNull(targetMacId?.takeIf { it in matchingIds }) else matchingIds
    if (scopedRefresh) {
        pushDisabled.remove(targetMacId)
    } else {
        pushDisabled.removeAll(targets.toSet())
    }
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
    if (id in pushDisabled) return
    val reg = activeExternalRegistration(id) ?: return
    if (!mac.supportsExternalProvider(reg.provider)) return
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
        if (state?.provider == reg.provider && state.regGeneration != null && state.status != "gone") return
        if (reg.isMacVerifiedLive(id, nowSec) || vault.pendingProbeAcks.any { it.macId == id }) return
    }
    val request = PushRegister(
        handle = reg.handle,
        env = reg.env,
        expiresAt = reg.expiresAtSec,
        provider = reg.provider,
        verified = false,
        p256dh = reg.p256dh,
        auth = reg.auth,
    )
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
    val generation = current.macs[id]?.pushState?.regGeneration
        ?: fcmRegistrationFor(id)?.verifiedByMac?.get(id)?.toULong()
        ?: unifiedPushRegistration?.verifiedByMac?.get(id)?.toULong()
    val packet = send(id, PushUnregister(generation)) ?: return
    unregisterPackets[packet] = id
}

internal fun PhoneEngine.clearPendingUnregister(id: String) {
    val prefs = store.preferences
    if (id in prefs.pendingPushUnregisterMacIds) {
        store.preferences = prefs.copy(pendingPushUnregisterMacIds = prefs.pendingPushUnregisterMacIds - id)
    }
}

internal suspend fun PhoneEngine.disablePush(macId: String?, provider: String? = null) {
    val targetProvider = provider ?: if (current.deliveryMode.unifiedPush) "unifiedpush" else "fcm"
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
        for (cached in vault.pushRegistrations.values) {
            if (cached.provider == targetProvider) vault.removePushRegistration(cached.relayUrl)
        }
    } else {
        registrationFor(macId, targetProvider)?.let { reg ->
            vault.savePushRegistration(
                reg.copy(
                    verifiedByMac = reg.verifiedByMac - macId,
                    verifiedExpiryByMac = reg.verifiedExpiryByMac - macId,
                ),
            )
        }
    }
}

internal fun PhoneEngine.pushState(id: String, state: PushState) {
    val mac = current.macs[id] ?: return
    val peer = sessions[id] ?: return
    if (!mac.online || !mac.caps.pushProbe || id in pushDisabled) return
    val provider = state.provider
    val reg = registrationFor(id, provider)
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
    val matchesActiveMode = (provider == "fcm" && current.deliveryMode.fcm) ||
        (provider == "unifiedpush" && current.deliveryMode.unifiedPush)
    if (generation != null && reg != null && matchesActiveMode) {
        // Registration alone provides a probe target. Only a verified state survives as proof of delivery.
        val verified = if (state.verified == true) reg.verifiedByMac + (id to generation.toLong())
            else reg.verifiedByMac - id
        val expiry = if (state.verified == true) reg.verifiedExpiryByMac + (id to reg.expiresAtForMac(id))
            else reg.verifiedExpiryByMac - id
        vault.savePushRegistration(reg.copy(verifiedByMac = verified, verifiedExpiryByMac = expiry))
        peer.registering = false
    }
    val newlyVerified = state.verified == true && mac.pushState?.verified != true
    // When MQTT delivers the device ACK before the HTTP response, the gateway emits verified=true with probeStatus="accepted".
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
    val expectedProvider = when {
        current.deliveryMode.unifiedPush -> "unifiedpush"
        current.deliveryMode.fcm -> "fcm"
        else -> null
    }
    check(
        expectedProvider != null && mac.online && mac.supportsExternalProvider(expectedProvider) &&
            id !in pushDisabled && mac.pushState?.status != "gone" && mac.pushState?.provider == expectedProvider,
    ) { "Push probe unavailable" }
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
