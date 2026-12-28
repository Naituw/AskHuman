package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.transport.DirectConnection
import com.naituw.humaninloop.transport.DirectDialResult
import kotlinx.coroutines.*

private const val DIRECT_OFFER_TIMEOUT_MS = 3_000L

internal class DirectAccelRuntime(val macId: String, val linkId: String) {
    var connection: DirectConnection? = null
    var readerJob: Job? = null
    var dialJob: Job? = null
    var offerTimer: Job? = null
    val waiters = mutableListOf<CompletableDeferred<Boolean>>()
}

/**
 * Messages that must stay on the Broker control plane even while a Broker Mac has an active
 * LAN direct acceleration link (matches iOS Phase 1 and Rust `local_transfer::on_direct`).
 */
internal fun shouldUseBrokerDirectAccel(message: WireMessage): Boolean = when (message) {
    is Hello, is DirectRequest, is PairDone, is Unpair,
    is PushAck, is PushProbeAck, is PushRegister, is PushUnregister, is PushProbe,
    -> false
    else -> true
}

/**
 * Shares a single LAN direct acceleration attempt across concurrent callers (automatic post-snapshot
 * upgrade and explicit local web preview opens). When [explicit] is true, retries even if a prior
 * attempt marked the Mac unreachable on the current network path.
 */
internal suspend fun PhoneEngine.ensureDirectAccel(macId: String, explicit: Boolean = false): Boolean {
    val waiter = command {
        if (!started || !current.foreground || isDirectMac(macId)) return@command null
        if (brokerConnection !is ConnectionState.Connected) return@command null
        val mac = current.macs[macId] ?: return@command null
        if (!mac.online || !mac.fullSynced || !mac.caps.localTransfer || !mac.caps.binary) return@command null
        val existing = directAccel[macId]
        if (existing?.connection != null) return@command CompletableDeferred(true)
        if (!explicit && (!autoDirectAcceleration || macId in directAccelUnreachable)) return@command null
        if (existing != null) {
            return@command CompletableDeferred<Boolean>().also { existing.waiters.add(it) }
        }
        val deferred = CompletableDeferred<Boolean>()
        if (!startDirectAccelAttempt(macId, explicit = explicit, initialWaiter = deferred)) {
            null
        } else {
            deferred
        }
    } ?: return false
    return waiter.await()
}

internal suspend fun PhoneEngine.maybeAutoConnectDirectAccel(macId: String) {
    if (!started || !autoDirectAcceleration || !current.foreground || isDirectMac(macId)) return
    if (brokerConnection !is ConnectionState.Connected) return
    val mac = current.macs[macId] ?: return
    if (!mac.online || !mac.fullSynced || !mac.caps.localTransfer || !mac.caps.binary) return
    if (macId in directAccel || macId in directAccelUnreachable) return
    startDirectAccelAttempt(macId, explicit = false, initialWaiter = null)
}

private suspend fun PhoneEngine.startDirectAccelAttempt(
    macId: String,
    explicit: Boolean,
    initialWaiter: CompletableDeferred<Boolean>?,
): Boolean {
    if (explicit) directAccelUnreachable.remove(macId)
    val linkId = randomDeviceId()
    val runtime = DirectAccelRuntime(macId, linkId)
    if (initialWaiter != null) runtime.waiters.add(initialWaiter)
    directAccel[macId] = runtime
    val sent = sendOverMqtt(macId, DirectRequest(id = linkId), priority = true)
    if (sent == null) {
        directAccel.remove(macId)
        completeDirectAccelWaiters(runtime, false)
        return false
    }
    runtime.offerTimer = scope.launch {
        delay(DIRECT_OFFER_TIMEOUT_MS)
        post {
            if (directAccel[macId]?.linkId == linkId && runtime.connection == null && runtime.dialJob == null) {
                finishDirectAccel(macId, linkId, null)
            }
        }
    }
    return true
}

private fun completeDirectAccelWaiters(runtime: DirectAccelRuntime, connected: Boolean) {
    if (runtime.waiters.isEmpty()) return
    val list = runtime.waiters.toList()
    runtime.waiters.clear()
    for (w in list) w.complete(connected)
}

internal suspend fun PhoneEngine.onDirectOffer(macId: String, offer: DirectOffer) {
    if (isDirectMac(macId)) return
    val runtime = directAccel[macId]?.takeIf {
        it.linkId == offer.id && it.dialJob == null && it.connection == null
    } ?: return
    runtime.offerTimer?.cancel()
    runtime.offerTimer = null
    if (offer.port !in 1..65535 || offer.hosts.isEmpty() || offer.secret.isBlank()) {
        finishDirectAccel(macId, offer.id, null)
        return
    }
    runtime.dialJob = scope.launch {
        val dialed = directDialer.dialOffer(offer, allowLoopback = allowDirectLoopback)
        post { finishDirectAccel(macId, offer.id, dialed) }
    }
}

private suspend fun PhoneEngine.finishDirectAccel(macId: String, linkId: String, result: DirectDialResult?) {
    val runtime = directAccel[macId]?.takeIf { it.linkId == linkId } ?: run {
        result?.connection?.close()
        return
    }
    runtime.offerTimer?.cancel()
    runtime.offerTimer = null
    runtime.dialJob = null
    val sessionAlive = started && current.foreground &&
        brokerConnection is ConnectionState.Connected &&
        current.macs[macId]?.fullSynced == true
    if (!sessionAlive) {
        result?.connection?.close()
        directAccel.remove(macId)
        completeDirectAccelWaiters(runtime, false)
        return
    }
    if (result == null) {
        directAccel.remove(macId)
        directAccelUnreachable.add(macId)
        completeDirectAccelWaiters(runtime, false)
        return
    }
    directAccelUnreachable.remove(macId)
    runtime.connection = result.connection
    updateMac(macId) {
        it.copy(directAccelerated = true, directAddress = "${result.target.host}:${result.target.port}")
    }
    completeDirectAccelWaiters(runtime, true)
    promoteHtmlDownloadsToDirect(macId)
    runtime.readerJob = scope.launch {
        try {
            while (isActive) {
                val frame = result.connection.readFrame() ?: break
                val handled = CompletableDeferred<Unit>()
                post {
                    try {
                        if (directAccel[macId]?.connection === result.connection) {
                            receiveBrokerDirectFrame(macId, frame)
                        }
                    } finally {
                        handled.complete(Unit)
                    }
                }
                handled.await()
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            // Handled below as unexpected direct loss with deterministic Broker recovery.
        }
        post { onBrokerDirectAccelLost(macId, result.connection) }
    }
}

private suspend fun PhoneEngine.receiveBrokerDirectFrame(macId: String, payload: ByteArray) {
    val user = broker?.username ?: return
    val frame = try { parseFrame(payload) } catch (_: IllegalArgumentException) { return }
    if (frame.sender != macId) return
    val secret = vault.pairing(macId) ?: return
    if (secret.isDirect || frame.kid != secret.kid) return
    val topic = topicDown(user, vault.phoneId)
    val opened = try { openMessage(secret.m2p, topic, frame) } catch (_: IllegalArgumentException) { return }
    handleOpenedMacMessage(macId, opened, fromBroker = false, wireBytes = payload.size)
}

internal fun PhoneEngine.sendOverBrokerDirectAccel(
    macId: String,
    payload: ByteArray,
    priority: Boolean,
): Int? {
    val runtime = directAccel[macId] ?: return null
    val conn = runtime.connection ?: return null
    val packetId = nextDirectPacketId--
    scope.launch {
        try {
            conn.sendFrame(payload, priority = priority)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            post { onBrokerDirectAccelLost(macId, conn) }
        }
    }
    return packetId
}

internal suspend fun PhoneEngine.onBrokerDirectAccelLost(macId: String, connection: DirectConnection) {
    val runtime = directAccel[macId] ?: return
    if (runtime.connection !== connection) return
    val failedId = runtime.linkId
    runtime.offerTimer?.cancel()
    runtime.dialJob?.cancel()
    runtime.readerJob?.cancel()
    runtime.connection = null
    connection.close()
    directAccel.remove(macId)
    completeDirectAccelWaiters(runtime, false)
    directAccelUnreachable.add(macId)
    updateMac(macId) { it.copy(directAccelerated = false, directAddress = null) }
    if (pages[macId]?.broker == false) finishPage(macId)

    val peer = sessions[macId] ?: return
    val mac = current.macs[macId] ?: return
    if (!mac.online || !mac.fullSynced || brokerConnection !is ConnectionState.Connected) return

    // Close barrier on MQTT ensures the Mac tears down the stale link and routes replies back via MQTT
    // before any replayed outbox items, resumed transfers, or resync requests arrive.
    sendOverMqtt(macId, DirectRequest(id = failedId, close = true), priority = true)

    peer.acknowledged.clear()
    peer.seen.clear()
    peer.sent.clear()
    peer.uploadsStarted.clear()

    replay(macId)
    resumeDownloads(macId)
    for (stream in listOf("inbox", "agents", "slot", "away", "marks", "follow")) {
        sendOverMqtt(macId, Resync(stream))
    }
}

internal suspend fun PhoneEngine.dropBrokerDirectAccel(macId: String, notifyMac: Boolean) {
    val runtime = directAccel.remove(macId) ?: return
    val hadConnection = runtime.connection != null
    runtime.offerTimer?.cancel()
    runtime.offerTimer = null
    runtime.dialJob?.cancel()
    runtime.dialJob = null
    runtime.readerJob?.cancel()
    runtime.readerJob = null
    runtime.connection?.close()
    runtime.connection = null
    completeDirectAccelWaiters(runtime, false)
    if (pages[macId]?.broker == false) finishPage(macId)
    if (macId in current.macs) {
        updateMac(macId) { it.copy(directAccelerated = false, directAddress = null) }
    }
    if (notifyMac && hadConnection && brokerConnection is ConnectionState.Connected && current.macs[macId]?.online == true) {
        sendOverMqtt(macId, DirectRequest(id = runtime.linkId, close = true), priority = true)
    }
}

internal suspend fun PhoneEngine.dropAllBrokerDirectAccel(notifyMac: Boolean) {
    for (id in directAccel.keys.toList()) {
        dropBrokerDirectAccel(id, notifyMac = notifyMac)
    }
}
