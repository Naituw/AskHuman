package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.*
import com.naituw.humaninloop.transport.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.catch
import java.io.IOException

private const val DIRECT_AUTH_TIMEOUT_MS = 3_000L
private const val DIRECT_PAIR_RETRY_DELAY_MS = 1_500L

internal class DirectPeerRuntime(val macId: String) {
    var connection: DirectConnection? = null
    var readerJob: Job? = null
    var dialJob: Job? = null
    var retryJob: Job? = null
    var authTimer: Job? = null
    var remainingTargets: List<DirectDialTarget>? = null
    val backoff = ReconnectPolicy()
    var lastError: String? = null
    val pendingPings = mutableMapOf<Long, CompletableDeferred<Boolean>>()
}

internal fun PhoneEngine.isDirectMac(macId: String): Boolean =
    vault.pairing(macId)?.isDirect == true

internal fun PhoneEngine.hasDirectMacs(): Boolean =
    current.macs.keys.any { isDirectMac(it) }

internal fun PhoneEngine.hasBrokerMacs(): Boolean =
    current.macs.keys.any { !isDirectMac(it) }

internal fun PhoneEngine.topicUser(macId: String): String? =
    if (isDirectMac(macId)) DIRECT_USER else broker?.username

internal fun PhoneEngine.wantsDirectPeer(macId: String): Boolean =
    started && isDirectMac(macId) && (current.foreground || current.deliveryMode.persistent) &&
        pairing?.code?.macId != macId

internal fun PhoneEngine.directPeer(macId: String): DirectPeerRuntime =
    directPeers.getOrPut(macId) { DirectPeerRuntime(macId) }

internal fun PhoneEngine.refreshConnectionState() {
    val hasBroker = hasBrokerMacs() || pairing?.isDirect == false
    val hasDirect = hasDirectMacs() || pairing?.isDirect == true
    val directState: ConnectionState = when {
        directPeers.values.any { it.connection != null } -> ConnectionState.Connected(MqttTransportVia.DIRECT)
        directPeers.values.any { it.dialJob != null } || pairing?.let { it.isDirect && it.directJob != null } == true ->
            ConnectionState.Connecting
        directPeers.values.any { it.retryJob != null } -> ConnectionState.Error(
            directPeers.values.firstNotNullOfOrNull { it.lastError } ?: "Could not reach the computer",
            permanent = false,
        )
        else -> ConnectionState.Disconnected
    }
    val effective = when {
        !hasBroker && hasDirect -> directState
        hasBroker && !hasDirect -> brokerConnection
        hasBroker && hasDirect -> when {
            brokerConnection is ConnectionState.Connected -> brokerConnection
            brokerConnection is ConnectionState.Error && (brokerConnection as ConnectionState.Error).permanent ->
                brokerConnection
            directState is ConnectionState.Connected -> directState
            brokerConnection !is ConnectionState.Disconnected -> brokerConnection
            else -> directState
        }
        else -> ConnectionState.Disconnected
    }
    if (current.connection != effective) {
        current = current.copy(connection = effective)
    }
}

internal fun PhoneEngine.updateDirectBrowser() {
    val needsForPairing = started && current.foreground && pairing?.isDirect == true
    val needsForPeers = started && current.macs.keys.any { id ->
        wantsDirectPeer(id) && directPeers[id]?.connection == null
    }
    if (!needsForPairing && !needsForPeers) {
        directBrowserJob?.cancel()
        directBrowserJob = null
        discoveredServices.clear()
        return
    }
    if (directBrowserJob != null) return
    directBrowserJob = scope.launch {
        directBrowser.browse()
            .catch { /* NSD discovery is best-effort; cached IPs and fixed hosts remain available. */ }
            .collect { endpoints ->
                post { onDirectServicesDiscovered(endpoints) }
            }
    }
}

private fun PhoneEngine.onDirectServicesDiscovered(endpoints: Map<String, DiscoveredDirectService>) {
    val previous = discoveredServices.toMap()
    discoveredServices.clear()
    discoveredServices.putAll(endpoints)
    for ((id, service) in endpoints) {
        if (previous[id] == service) continue
        val attempt = pairing
        if (attempt != null && attempt.isDirect && attempt.code.macId == id && !attempt.requestSent) {
            attempt.failedTargets.clear()
            dialDirectPairing(attempt)
        } else if (wantsDirectPeer(id)) {
            val peer = directPeer(id)
            if (peer.connection == null) {
                peer.dialJob?.cancel()
                peer.dialJob = null
                peer.retryJob?.cancel()
                peer.retryJob = null
                peer.remainingTargets = null
                connectDirectPeer(id, resetBackoff = true)
            }
        }
    }
}

internal fun PhoneEngine.startDirectPeers(resetBackoff: Boolean = false) {
    updateDirectBrowser()
    for (id in current.macs.keys.toList()) {
        if (wantsDirectPeer(id)) connectDirectPeer(id, resetBackoff = resetBackoff)
    }
    refreshConnectionState()
}

internal fun PhoneEngine.connectDirectPeer(
    macId: String,
    resetBackoff: Boolean = false,
    remaining: List<DirectDialTarget>? = null,
) {
    if (!wantsDirectPeer(macId)) return
    val endpoint = vault.pairing(macId)?.direct ?: return
    val peer = directPeer(macId)
    if (peer.connection != null || peer.dialJob != null) return
    if (resetBackoff) peer.backoff.onConfigChanged()
    peer.retryJob?.cancel()
    peer.retryJob = null
    val targets = remaining ?: directDialTargets(
        endpoint.port, endpoint.fixedHost, endpoint.hosts, discoveredServices[macId],
    )
    if (targets.isEmpty()) {
        scheduleDirectRetry(macId, "No reachable direct address")
        return
    }
    peer.dialJob = scope.launch {
        val result = directDialer.dial(targets, allowLoopback = allowDirectLoopback)
        post {
            if (directPeers[macId] !== peer) {
                result?.connection?.close()
                return@post
            }
            peer.dialJob = null
            if (!wantsDirectPeer(macId) || peer.connection != null) {
                result?.connection?.close()
                refreshConnectionState()
                updateDirectBrowser()
                return@post
            }
            if (result == null) {
                scheduleDirectRetry(macId, "Could not reach the computer")
                return@post
            }
            val left = targets.filterNot { it == result.target }
            peer.remainingTargets = left
            peer.authTimer?.cancel()
            peer.authTimer = scope.launch {
                delay(DIRECT_AUTH_TIMEOUT_MS)
                post {
                    if (directPeers[macId]?.connection === result.connection && peer.remainingTargets != null) {
                        onDirectPeerLost(macId, result.connection, "Authentication timed out")
                    }
                }
            }
            installDirectConnection(macId, result.connection, result.target)
        }
    }
    refreshConnectionState()
    updateDirectBrowser()
}

internal suspend fun PhoneEngine.installDirectConnection(
    macId: String,
    connection: DirectConnection,
    target: DirectDialTarget,
) {
    val peer = directPeer(macId)
    peer.readerJob?.cancel()
    peer.connection?.takeIf { it !== connection }?.close()
    peer.connection = connection
    peer.lastError = null
    val bgKeepalive = !current.foreground && current.deliveryMode.persistent
    connection.setBackgroundKeepalive(bgKeepalive)
    updateMac(macId) { it.copy(isDirect = true, directAddress = "${target.host}:${target.port}") }
    refreshConnectionState()
    updateDirectBrowser()
    peer.readerJob = scope.launch {
        var reason: String? = null
        try {
            while (isActive) {
                val frame = connection.readFrame() ?: break
                val handled = CompletableDeferred<Unit>()
                post {
                    try {
                        if (directPeers[macId]?.connection === connection) {
                            receiveDirectFrame(macId, frame)
                        }
                    } finally {
                        handled.complete(Unit)
                    }
                }
                handled.await()
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            reason = error.message
        }
        post { onDirectPeerLost(macId, connection, reason) }
    }
    hello(macId)
}

internal suspend fun PhoneEngine.onDirectPeerLost(
    macId: String,
    connection: DirectConnection,
    reason: String? = null,
) {
    val peer = directPeers[macId] ?: return
    if (peer.connection !== connection) return
    peer.authTimer?.cancel()
    peer.authTimer = null
    peer.readerJob?.cancel()
    peer.readerJob = null
    peer.connection = null
    connection.close()
    failDirectPings(peer)
    clearDirectPackets(macId)
    val remaining = peer.remainingTargets
    peer.remainingTargets = null
    peerOffline(macId)
    updateMac(macId) { it.copy(directAddress = null) }
    if (!wantsDirectPeer(macId)) {
        refreshConnectionState()
        updateDirectBrowser()
        return
    }
    if (!remaining.isNullOrEmpty()) {
        connectDirectPeer(macId, remaining = remaining)
    } else {
        scheduleDirectRetry(macId, reason ?: "Connection lost")
    }
}

private fun PhoneEngine.scheduleDirectRetry(macId: String, reason: String) {
    val peer = directPeer(macId)
    peer.lastError = reason
    peer.retryJob?.cancel()
    val wait = peer.backoff.nextDelayMillis(isPermanentAuthOrQuotaFailure = false) ?: return
    peer.retryJob = scope.launch {
        delay(wait)
        post {
            if (directPeers[macId] === peer) {
                peer.retryJob = null
                connectDirectPeer(macId)
            }
        }
    }
    refreshConnectionState()
    updateDirectBrowser()
}

internal suspend fun PhoneEngine.stopDirectPeer(macId: String, resetBackoff: Boolean = true) {
    val peer = directPeers[macId] ?: return
    peer.authTimer?.cancel()
    peer.authTimer = null
    peer.dialJob?.cancel()
    peer.dialJob = null
    peer.retryJob?.cancel()
    peer.retryJob = null
    peer.readerJob?.cancel()
    peer.readerJob = null
    peer.remainingTargets = null
    peer.connection?.close()
    peer.connection = null
    if (resetBackoff) peer.backoff.onConfigChanged()
    failDirectPings(peer)
    clearDirectPackets(macId)
    if (macId in current.macs) {
        peerOffline(macId)
        updateMac(macId) { it.copy(directAddress = null) }
    }
    refreshConnectionState()
    updateDirectBrowser()
}

internal suspend fun PhoneEngine.stopAllDirectPeers(resetBackoff: Boolean = true) {
    for (id in directPeers.keys.toList()) {
        stopDirectPeer(id, resetBackoff = resetBackoff)
    }
    directPeers.clear()
    updateDirectBrowser()
    refreshConnectionState()
}

private fun failDirectPings(peer: DirectPeerRuntime) {
    val pings = peer.pendingPings.values.toList()
    peer.pendingPings.clear()
    pings.forEach { it.complete(false) }
}

private fun PhoneEngine.clearDirectPackets(macId: String) {
    probePackets.entries.removeAll { it.value.macId == macId && it.key < 0 }
    unregisterPackets.entries.removeAll { it.value == macId && it.key < 0 }
}

internal fun PhoneEngine.sendDirectFrameAsync(
    macId: String,
    payload: ByteArray,
    priority: Boolean,
): Int? {
    val peer = directPeers[macId] ?: return null
    val conn = peer.connection ?: return null
    val packetId = nextDirectPacketId--
    scope.launch {
        try {
            conn.sendFrame(payload, priority = priority)
            post {
                if (directPeers[macId]?.connection === conn) {
                    onPacketAcknowledged(packetId)
                }
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            post { onDirectPeerLost(macId, conn, error.message ?: "Direct send failed") }
        }
    }
    return packetId
}

internal data class DirectProbeHandle(
    val macId: String,
    val connection: DirectConnection,
    val token: Long,
    val waiter: CompletableDeferred<Boolean>,
)

/** Prepares direct ping probes inside the actor without blocking mailbox processing. */
internal suspend fun PhoneEngine.startDirectProbes(minIdleMs: Long): Pair<Boolean, List<DirectProbeHandle>> {
    val active = directPeers.entries.mapNotNull { (id, peer) ->
        peer.connection?.let { id to it }
    }
    if (active.isEmpty()) return false to emptyList()
    val handles = mutableListOf<DirectProbeHandle>()
    for ((macId, conn) in active) {
        if (minIdleMs > 0L && elapsedRealtimeMs() - conn.lastReceivedElapsedMs < minIdleMs) continue
        val peer = directPeers[macId]
        if (peer == null || peer.connection !== conn) continue
        var token = nowMs()
        while (token in peer.pendingPings) token++
        val waiter = CompletableDeferred<Boolean>()
        peer.pendingPings[token] = waiter
        if (send(macId, Ping(token)) != null) {
            handles.add(DirectProbeHandle(macId, conn, token, waiter))
        } else {
            peer.pendingPings.remove(token)
            waiter.complete(false)
            handles.add(DirectProbeHandle(macId, conn, token, waiter))
        }
    }
    return true to handles
}

internal suspend fun PhoneEngine.awaitDirectProbes(
    handles: List<DirectProbeHandle>,
    timeoutMs: Long,
): Boolean {
    var allAlive = true
    for (handle in handles) {
        val ok = withTimeoutOrNull(timeoutMs) { handle.waiter.await() } == true
        if (!ok) {
            post {
                directPeers[handle.macId]?.pendingPings?.remove(handle.token)
                onDirectPeerLost(handle.macId, handle.connection, "Direct ping timed out")
            }
            allAlive = false
        }
    }
    return allAlive
}

internal suspend fun PhoneEngine.ensureDirectPeerReady(macId: String, timeoutMs: Long = 3_000L): Boolean {
    val dial = command {
        if (!isDirectMac(macId)) return@command null
        val peer = directPeer(macId)
        if (peer.connection != null) return@command null
        connectDirectPeer(macId, resetBackoff = true)
        peer.dialJob
    }
    if (dial != null) {
        withTimeoutOrNull(timeoutMs) { dial.join() }
    }
    return command { directPeers[macId]?.connection != null }
}

internal suspend fun PhoneEngine.receiveDirectFrame(macId: String, payload: ByteArray) {
    val frame = try { parseFrame(payload) } catch (_: IllegalArgumentException) { return }
    if (frame.sender != macId) return
    val secret = vault.pairing(macId) ?: return
    if (frame.kid != secret.kid) return
    val topic = topicDown(DIRECT_USER, vault.phoneId)
    val opened = try { openMessage(secret.m2p, topic, frame) } catch (_: IllegalArgumentException) { return }
    handleOpenedMacMessage(macId, opened, fromBroker = false, wireBytes = payload.size)
}

internal fun PhoneEngine.dialDirectPairing(attempt: PairAttempt) {
    val endpoint = attempt.direct ?: return
    if (pairing !== attempt || attempt.requestSent) return
    attempt.directJob?.cancel()
    attempt.directJob = scope.launch {
        while (isActive) {
            val targets = CompletableDeferred<List<DirectDialTarget>>()
            post {
                if (pairing !== attempt || attempt.requestSent) {
                    targets.complete(emptyList())
                } else {
                    val all = directDialTargets(
                        endpoint.port, endpoint.fixedHost, endpoint.hosts, discoveredServices[attempt.code.macId],
                    )
                    val available = all.filterNot { it in attempt.failedTargets }
                    targets.complete(available.ifEmpty {
                        attempt.failedTargets.clear()
                        all
                    })
                }
            }
            val candidates = targets.await()
            if (candidates.isEmpty()) {
                delay(DIRECT_PAIR_RETRY_DELAY_MS)
                continue
            }
            val dialed = directDialer.dial(candidates, allowLoopback = allowDirectLoopback)
            if (dialed == null) {
                delay(DIRECT_PAIR_RETRY_DELAY_MS)
                continue
            }
            val installed = CompletableDeferred<Boolean>()
            post {
                if (pairing !== attempt || attempt.requestSent) {
                    dialed.connection.close()
                    installed.complete(false)
                } else {
                    attempt.directConnection = dialed.connection
                    attempt.authTimer?.cancel()
                    attempt.authTimer = scope.launch {
                        delay(DIRECT_AUTH_TIMEOUT_MS)
                        post {
                            if (pairing === attempt && attempt.directConnection === dialed.connection &&
                                current.pairing?.stage == PairingStage.SAS
                            ) {
                                dialed.connection.close()
                            }
                        }
                    }
                    sendDirectPairRequest(attempt, dialed.connection)
                    installed.complete(true)
                }
            }
            if (!installed.await()) return@launch
            val conn = dialed.connection
            var completed = false
            try {
                while (isActive) {
                    val frame = conn.readFrame() ?: break
                    val done = CompletableDeferred<Boolean>()
                    post {
                        val finished = if (pairing === attempt && attempt.directConnection === conn) {
                            handleDirectPairFrame(attempt, frame)
                        } else {
                            true
                        }
                        done.complete(finished)
                    }
                    if (done.await()) {
                        completed = true
                        return@launch
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                // Handled uniformly below as target loss or confirmation drop.
            }
            if (completed) return@launch
            val shouldContinue = CompletableDeferred<Boolean>()
            post {
                if (pairing !== attempt || attempt.directConnection !== conn) {
                    shouldContinue.complete(false)
                } else {
                    attempt.authTimer?.cancel()
                    attempt.authTimer = null
                    conn.close()
                    attempt.directConnection = null
                    attempt.requestSent = false
                    if (current.pairing?.stage == PairingStage.CONFIRMING) {
                        endPairing("Could not reach the computer")
                        shouldContinue.complete(false)
                    } else {
                        attempt.failedTargets.add(dialed.target)
                        current = current.copy(
                            pairing = current.pairing?.copy(stage = PairingStage.WAITING, sasCode = null),
                        )
                        shouldContinue.complete(true)
                    }
                }
            }
            if (!shouldContinue.await()) return@launch
        }
    }
    refreshConnectionState()
}

private fun PhoneEngine.sendDirectPairRequest(attempt: PairAttempt, conn: DirectConnection) {
    attempt.requestSent = true
    val request = PairRequest(vault.phoneId, phoneName, attempt.ek, appVersion, platform = "android")
    val payload = sealMessage(attempt.ticket, attempt.topic, vault.phoneId, KID_TICKET, WireCodec.plain(request, nowMs()))
    current = current.copy(pairing = current.pairing?.copy(stage = PairingStage.SAS, sasCode = sasCode(attempt.keys.sas)))
    scope.launch {
        try {
            conn.sendFrame(payload, priority = true)
        } catch (_: Exception) {
            conn.close()
        }
    }
}

/** Returns true when the pairing socket has been handed off or terminated and the pairing reader must stop. */
private suspend fun PhoneEngine.handleDirectPairFrame(attempt: PairAttempt, payload: ByteArray): Boolean {
    val frame = try { parseFrame(payload) } catch (_: IllegalArgumentException) { return false }
    if (frame.sender != attempt.code.macId) return false
    val downTopic = topicDown(DIRECT_USER, vault.phoneId)
    if (frame.kid == KID_PAIR) {
        if (receivePair(attempt, downTopic, frame, down = true)) {
            return pairing !== attempt
        }
        return false
    }
    if (frame.kid == KID_TICKET) {
        receivePair(attempt, attempt.topic, frame, down = false)
        return pairing !== attempt
    }
    return false
}
