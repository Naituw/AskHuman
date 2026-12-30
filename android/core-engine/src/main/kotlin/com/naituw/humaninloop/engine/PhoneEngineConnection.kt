package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.*
import com.naituw.humaninloop.transport.*
import kotlinx.coroutines.*
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import java.io.IOException
import java.security.SecureRandom

private const val LINK_PROBE_TIMEOUT_MS = 4_000L
private const val LINK_REPAIR_COOLDOWN_MS = 10_000L
private val probeRandom = SecureRandom()

internal val DeliveryMode.persistent get() = this == DeliveryMode.BG_MQTT || this == DeliveryMode.HYBRID
internal val DeliveryMode.fcm get() = this == DeliveryMode.FCM || this == DeliveryMode.HYBRID
internal val DeliveryMode.unifiedPush get() = this == DeliveryMode.UNIFIED_PUSH

internal class PeerSession(val nonce: String, val deferred: Boolean) {
    var inboxRev: ULong? = null
    var agentsRev: ULong? = null
    var slotRev: ULong? = null
    var followRev: ULong? = null
    val watchText = mutableMapOf<String, JsonObject>()
    val acknowledged = mutableSetOf<String>()
    val seen = mutableSetOf<String>()
    var registering = false
    var discoveredTodos = false
    val sent = mutableSetOf<String>()
    // A null outcome means the snapshot omitted this request without reporting its resolution.
    val deferredResolutions = mutableMapOf<String, ResolvedOutcome?>()
    val uploadsStarted = mutableSetOf<String>()
}

internal suspend fun PhoneEngine.changeForeground(foreground: Boolean) {
    if (current.foreground == foreground) return
    current = current.copy(foreground = foreground)
    if (!started) return
    if (foreground) {
        loadLocal()
        directAccelUnreachable.clear()
    } else {
        flushTraffic()
        dropAllBrokerDirectAccel(notifyMac = true)
    }
    if (!foreground && !current.deliveryMode.persistent) {
        disconnect()
        stopAllDirectPeers(resetBackoff = false)
        return
    }
    // Update direct peers independently of broker state.
    if (hasDirectMacs()) {
        for ((id, mac) in current.macs.toList()) {
            if (!isDirectMac(id)) continue
            val conn = directPeers[id]?.connection
            if (conn == null) {
                connectDirectPeer(id, resetBackoff = foreground)
            } else if (!foreground) {
                conn.setBackgroundKeepalive(true)
                suspendViews()
                hello(id)
            } else {
                conn.setBackgroundKeepalive(false)
                val peer = sessions[id]
                if (peer == null || peer.deferred) hello(id)
                else if (mac.online) {
                    resumeViews(id)
                    scope.launch { probeConnection(timeoutMs = 6_000L, minIdleMs = 15_000L) }
                }
            }
        }
        updateDirectBrowser()
        refreshConnectionState()
    } else {
        updateDirectBrowser()
    }
    val client = mqtt
    if (client == null) {
        connectIfNeeded()
        return
    }
    if (brokerConnection !is ConnectionState.Connected) return
    client.setProactivePingIntervalSecs(if (foreground) minOf(KEEPALIVE_SECS, keepAlive) else null)
    if (!foreground) {
        publishPresence(true, false)
        suspendViews()
        return
    }
    // The presence is shared. On a warm connection any full handshake is sufficient for catch-up.
    if (current.macs.values.any { !it.isDirect && it.online && sessions[it.macId]?.deferred == false }) {
        publishPresence(true, true)
    }
    for ((id, mac) in current.macs) {
        if (isDirectMac(id)) continue
        val peer = sessions[id]
        if (peer == null || peer.deferred) hello(id)
        else if (mac.online) {
            resumeViews(id)
            maybeAutoConnectDirectAccel(id)
        }
    }
    // Verify a background-idle socket is not silently half-open after Doze or NAT expiry.
    scope.launch { client.probeAlive(timeoutMs = 6_000L, minIdleMs = 15_000L) }
}

internal fun PhoneEngine.connectIfNeeded() {
    if (!started || mqtt != null || (brokerConnection as? ConnectionState.Error)?.permanent == true) return
    if (!current.foreground && !current.deliveryMode.persistent) return
    if (!hasBrokerMacs() && pairing?.isDirect != false) return
    val config = broker ?: return
    reconnectJob?.cancel()
    brokerConnection = ConnectionState.Connecting
    refreshConnectionState()
    val client = mqttFactory { delta -> post { recordTraffic(config.host, delta) } }
    mqtt = client
    keepAlive = if (current.deliveryMode.persistent) store.preferences.bgKeepAliveSecs else KEEPALIVE_SECS
    val options = MqttConfig(
        config.host, config.port, config.wsPort, config.username, config.password, "ah-" + vault.phoneId,
        keepAliveSecs = keepAlive,
        proactivePingIntervalSecs = if (current.foreground) minOf(KEEPALIVE_SECS, keepAlive) else null,
        willTopic = topicPresence(config.username, vault.phoneId), willPayload = presence(false, false),
        insecureLocal = config.insecureLocal,
        preferredVia = MqttTransportVia.entries.find { it.name == config.lastVia && it != MqttTransportVia.DIRECT },
    )
    fun transportTask(action: suspend () -> Unit) = scope.launch {
        try {
            action()
        } catch (error: IOException) {
            post { if (mqtt === client) connectionLost(error.message ?: "Connection lost") }
        }
    }
    reader = transportTask {
        client.events.collect { event -> post { if (mqtt === client) onMqtt(event) } }
    }
    connectionAttempt = transportTask {
        try {
            client.connect(options)
        } catch (_: IllegalArgumentException) {
            // CONNECT encoding failed locally. Do not include credentials in the error.
            post {
                if (mqtt !== client) return@post
                val reason = "Invalid MQTT connection settings or credentials"
                connectionLost(reason, permanent = true)
                emit(EngineEvent.Error(reason))
            }
        }
    }
}

internal suspend fun PhoneEngine.subscribeOrReconnect(topics: List<String>): Boolean {
    val subscribed = try {
        mqtt?.subscribe(topics) == true
    } catch (_: IOException) {
        false
    }
    if (!subscribed) connectionLost("Subscription failed")
    return subscribed
}

private suspend fun PhoneEngine.onMqtt(event: MqttEvent) {
    when (event) {
        is MqttEvent.Connected -> {
            val config = broker ?: return
            val brokerPairing = pairing?.takeIf { !it.isDirect }
            val topics = listOfNotNull(
                topicDown(config.username, vault.phoneId), topicPresenceFilter(config.username), brokerPairing?.topic,
            )
            if (!subscribeOrReconnect(topics)) return
            backoff.onConnected()
            mqtt?.setProactivePingIntervalSecs(if (current.foreground) minOf(KEEPALIVE_SECS, keepAlive) else null)
            if (vault.broker != null && brokerPairing == null && config.lastVia != event.via.name) {
                vault.saveBroker(config.copy(lastVia = event.via.name))
            }
            brokerConnection = ConnectionState.Connected(event.via)
            refreshConnectionState()
            if (!current.foreground) publishPresence(true, false)
            brokerPairing?.let { sendPairRequest(it) }
            for (id in current.macs.keys) {
                if (!isDirectMac(id)) hello(id)
            }
        }
        is MqttEvent.Disconnected -> connectionLost(event.reason, event.isPermanentAuthOrQuotaFailure)
        is MqttEvent.PubAck -> onPacketAcknowledged(event.packetId)
        is MqttEvent.Message -> receive(event)
    }
}

internal suspend fun PhoneEngine.onPacketAcknowledged(packetId: Int) {
    probePackets.remove(packetId)?.let { vault.removePendingProbeAck(it.macId, it.probeNonce) }
    unregisterPackets.remove(packetId)?.let { id ->
        clearPendingUnregister(id)
        if (id !in pushDisabled) registerIfNeeded(id)
    }
}

private suspend fun PhoneEngine.connectionLost(reason: String, permanent: Boolean = false) {
    disconnect(clean = false)
    if (permanent && pairing?.isDirect == false) endPairing(reason)
    brokerConnection = ConnectionState.Error(reason, permanent)
    refreshConnectionState()
    val wait = backoff.nextDelayMillis(permanent) ?: return
    reconnectJob = scope.launch {
        delay(wait)
        post { connectIfNeeded() }
    }
}

internal suspend fun PhoneEngine.disconnect(clean: Boolean = true) {
    reconnectJob?.cancel()
    linkProbeTimer?.cancel()
    linkProbeTimer = null
    linkProbeToken = null
    if (clean) backoff.onDisconnected()
    if (clean && brokerConnection is ConnectionState.Connected) publishPresence(false, false)
    reader?.cancelAndJoin()
    connectionAttempt?.cancelAndJoin()
    if (clean) mqtt?.disconnect() else mqtt?.disconnectImmediately()
    mqtt = null
    flushTraffic()
    presenceFg = null
    probePackets.entries.removeAll { it.key >= 0 }
    unregisterPackets.entries.removeAll { it.key >= 0 }
    brokerConnection = ConnectionState.Disconnected
    val brokerMacIds = current.macs.keys.filter { !isDirectMac(it) }.toSet()
    for (id in brokerMacIds) {
        finishPage(id)
        dropBrokerDirectAccel(id, notifyMac = false)
        directAccelUnreachable.remove(id)
        sessions.remove(id)
        failLinks(id)
    }
    if (watchingTodos in brokerMacIds) watchingTodos = null
    historyReads.entries.removeAll { it.value.key.macId in brokerMacIds }
    current = current.copy(
        macs = current.macs.mapValues { (id, mac) -> if (id in brokerMacIds) mac.offline() else mac },
        watches = current.watches.mapValues { (key, watch) -> if (key.macId in brokerMacIds) WatchState() else watch },
        todos = current.todos.mapValues { (_, todo) ->
            if (todo.proxyMacId in brokerMacIds) todo.copy(proxyMacId = null) else todo
        },
    )
    refreshConnectionState()
}

private fun MacRuntimeState.offline() =
    copy(online = false, syncDeferred = false, fullSynced = false, directAccelerated = false, directAddress = if (isDirect) directAddress else null)

internal suspend fun PhoneEngine.peerOffline(id: String) {
    finishPage(id)
    dropBrokerDirectAccel(id, notifyMac = false)
    directAccelUnreachable.remove(id)
    sessions.remove(id)
    failLinks(id)
    updateMac(id) { it.offline() }
    current = current.copy(watches = current.watches.mapValues { (key, value) ->
        if (key.macId == id) WatchState() else value
    })
    if (watchingTodos == id) watchingTodos = null
    routeTodos()
}

internal suspend fun PhoneEngine.handleNetworkPathChanged(satisfied: Boolean, interfaceFingerprint: String) {
    val previous = lastNetworkPath
    if (previous != null && previous.first == satisfied && previous.second == interfaceFingerprint) return
    lastNetworkPath = satisfied to interfaceFingerprint
    if (!started) return

    if (previous != null) {
        stopAllDirectPeers(resetBackoff = true)
        for (id in directAccel.keys.toList()) {
            val conn = directAccel[id]?.connection
            if (conn != null) onBrokerDirectAccelLost(id, conn)
            else dropBrokerDirectAccel(id, notifyMac = false)
        }
        directAccelUnreachable.clear()
    }

    if (satisfied) {
        startDirectPeers(resetBackoff = true)
        pairing?.takeIf { it.isDirect }?.let { dialDirectPairing(it) }
    } else if (previous?.first == true && brokerConnection is ConnectionState.Connected) {
        disconnect(clean = false)
        return
    }

    val wantsBroker = (current.foreground || current.deliveryMode.persistent) &&
        (hasBrokerMacs() || pairing?.isDirect == false)
    if (!satisfied || !wantsBroker) return

    val permanentErr = (brokerConnection as? ConnectionState.Error)?.permanent == true
    when {
        permanentErr -> Unit
        mqtt == null -> {
            reconnectJob?.cancel()
            reconnectJob = null
            backoff.onConfigChanged()
            connectIfNeeded()
        }
        brokerConnection is ConnectionState.Connected -> {
            for (id in current.macs.keys.toList()) maybeAutoConnectDirectAccel(id)
            if (previous != null && previous.second != interfaceFingerprint && linkProbeToken == null) {
                probeBrokerLink()
            }
        }
    }
}

internal suspend fun PhoneEngine.handleCheckLink(macId: String) {
    if (!started || !current.foreground || macId !in current.macs) return
    if (isDirectMac(macId)) {
        connectDirectPeer(macId, resetBackoff = true)
        if (current.macs[macId]?.fullSynced == true) {
            send(macId, Resync("inbox"))
            send(macId, Resync("agents"))
        }
        return
    }
    val now = nowMs()
    val last = lastRepairAt[macId]
    if (last != null && now - last < LINK_REPAIR_COOLDOWN_MS) return
    lastRepairAt[macId] = now
    when {
        brokerConnection is ConnectionState.Connected -> {
            probeBrokerLink()
            mendSession(macId)
        }
        mqtt == null -> {
            reconnectJob?.cancel()
            reconnectJob = null
            if ((brokerConnection as? ConnectionState.Error)?.permanent == true) {
                brokerConnection = ConnectionState.Disconnected
            }
            backoff.onConfigChanged()
            connectIfNeeded()
        }
    }
}

private suspend fun PhoneEngine.mendSession(macId: String) {
    val mac = current.macs[macId] ?: return
    if (mac.online && mac.fullSynced) {
        send(macId, Resync("inbox"))
    } else if (mac.online || macId !in sessions) {
        hello(macId)
    }
}

internal fun PhoneEngine.probeBrokerLink() {
    val user = broker?.username ?: return
    val client = mqtt ?: return
    if (brokerConnection !is ConnectionState.Connected) return
    val token = ByteArray(16).also(probeRandom::nextBytes)
    linkProbeToken = token
    linkProbeTimer?.cancel()
    linkProbeTimer = scope.launch {
        delay(LINK_PROBE_TIMEOUT_MS)
        post { onBrokerLinkProbeTimedOut(token) }
    }
    val topic = topicDown(user, vault.phoneId)
    scope.launch {
        val published = try {
            client.publish(topic, token, retain = false, priority = true) != null
        } catch (_: Exception) {
            false
        }
        if (!published) post { onBrokerLinkProbeTimedOut(token) }
    }
}

private suspend fun PhoneEngine.onBrokerLinkProbeTimedOut(token: ByteArray) {
    val active = linkProbeToken ?: return
    if (!active.contentEquals(token)) return
    linkProbeToken = null
    linkProbeTimer?.cancel()
    linkProbeTimer = null
    if (!started || brokerConnection !is ConnectionState.Connected) return
    disconnect(clean = false)
    backoff.onConfigChanged()
    connectIfNeeded()
}

private fun PhoneEngine.presence(online: Boolean, foreground: Boolean) = WireCodec.json.encodeToString(
    Presence(if (online) 1 else 0, nowMs() / 1000, "phone", fg = if (foreground) 1 else 0),
).encodeToByteArray()

private suspend fun PhoneEngine.publishPresence(online: Boolean, foreground: Boolean) {
    if (online && presenceFg == foreground) return
    val user = broker?.username ?: return
    val topic = topicPresence(user, vault.phoneId)
    if (mqtt?.publish(topic, presence(online, foreground), retain = true, priority = true) != null) {
        presenceFg = foreground
    }
}

internal suspend fun PhoneEngine.hello(id: String) {
    val direct = isDirectMac(id)
    val deferred = !current.foreground
    if (direct) {
        if (directPeers[id]?.connection == null) return
        if (deferred && (!capabilities.bgMqttPush || !current.deliveryMode.persistent)) return
    } else {
        dropBrokerDirectAccel(id, notifyMac = false)
        directAccelUnreachable.remove(id)
        if (deferred && (!capabilities.bgMqttPush || store.meta(id).cachedCaps?.bgMqttPush == false)) return
    }
    val displayed = if (deferred) store.displayedForHello(id) else null
    val nonce = randomMsgId()
    val bgPush = if (direct) capabilities.bgMqttPush && current.deliveryMode.persistent else capabilities.bgMqttPush
    val hello = with(capabilities) {
        Hello(
            nonce, appVersion, phoneName, platform = "android", deviceIcon = phoneIcon,
            bgMqttPush = bgPush, deferSync = deferred && bgPush,
            displayedRequestIds = displayed?.displayedRequestIds.orEmpty(),
            displayedOverflow = displayed?.displayedOverflow == true,
            binary = binary, compression = compression, inlineSnapshot = inlineSnapshot,
            trafficUsage = if (direct) false else trafficUsage,
            lifecycleResults = lifecycleResults, leanWatch = leanWatch, leanAgents = leanAgents,
            inlineAssets = inlineAssets, messageRefs = messageRefs, agentRefs = agentRefs, sessionMarks = sessionMarks,
            foreground = if (direct) current.foreground else null,
        )
    }
    if (direct) {
        directPeers[id]?.connection?.setBackgroundKeepalive(deferred && bgPush)
    }
    sessions[id] = PeerSession(nonce, deferred && bgPush)
    updateMac(id) { it.offline() }
    send(id, hello)
}

private suspend fun PhoneEngine.acknowledgeHello(id: String, ack: HelloAck) {
    val session = sessions[id] ?: return
    val mac = current.macs[id] ?: return
    if (ack.nonce != session.nonce || mac.online || (ack.syncDeferred && !session.deferred)) return
    val direct = isDirectMac(id)
    if (!direct && current.foreground && !ack.syncDeferred) publishPresence(true, true)
    if (direct) {
        directPeers[id]?.let { peer ->
            peer.authTimer?.cancel()
            peer.authTimer = null
            peer.remainingTargets = null
            peer.backoff.onConnected()
        }
        vault.pairing(id)?.let { secret ->
            val ep = secret.direct
            if (ep != null) {
                val nextHosts = ack.directHosts ?: ep.hosts
                val nextPort = ack.directPort?.takeIf { it in 1..65535 } ?: ep.port
                val nextFixed = if (ack.directPort != null || ack.directFixedHost != null) {
                    ack.directFixedHost?.takeIf { it.isNotBlank() }
                } else {
                    ep.fixedHost
                }
                val updated = ep.copy(port = nextPort, hosts = nextHosts, fixedHost = nextFixed)
                if (updated != ep) vault.savePairing(secret.copy(direct = updated))
            }
        }
    }
    val name = ack.macName.ifBlank { mac.name }
    val old = store.meta(id)
    val icon = DeviceIcon.normalize(ack.macIcon)?.id ?: old.macIcon ?: vault.pairing(id)?.macIcon
    val meta = old.copy(
        macName = name, macIcon = icon, lastEpoch = ack.epoch, lastSeenAtMs = nowMs(), cachedCaps = ack.caps,
        marksSnapshot = old.marksSnapshot.takeIf { ack.caps.sessionMarks }, marksRev = null,
    )
    store.saveMeta(id, meta)
    updateMac(id) {
        it.copy(
            name = name, icon = meta.iconOverride ?: icon, online = true, epoch = ack.epoch, caps = capabilities.available(ack.caps),
            slot = ack.slot, away = null, syncDeferred = ack.syncDeferred, lastSeenAtMs = meta.lastSeenAtMs,
            marks = if (ack.caps.sessionMarks && capabilities.sessionMarks) it.marks else emptyMap(), marksRev = null,
        )
    }
    flushProbes()
    registerIfNeeded(id)
    if (!current.foreground || ack.syncDeferred) return
    current = current.copy(agents = current.agents - id)
    resumeViews(id)
    resumeDownloads(id)
    if (!direct && capabilities.trafficUsage && ack.caps.trafficUsage) sendTraffic(id, want = true)
}

internal suspend fun PhoneEngine.sendOverMqtt(
    id: String,
    message: WireMessage,
    blob: ByteArray? = null,
    priority: Boolean = message is PushAck || message is PushProbeAck,
): Int? {
    val mac = current.macs[id] ?: return null
    if (!mac.online && message !is Hello && message !is PairDone && message !is Unpair) return null
    val keys = vault.pairing(id) ?: return null
    if (keys.isDirect) return null
    val user = broker?.username ?: return null
    val topic = topicUp(user, id)
    val payload = sealOutboundPayload(mac, keys, topic, message, blob)
    return mqtt?.publish(topic, payload, priority = priority)
}

private fun PhoneEngine.sealOutboundPayload(
    mac: MacRuntimeState,
    keys: PairedMacSecret,
    topic: String,
    message: WireMessage,
    blob: ByteArray?,
): ByteArray {
    val binary = capabilities.binary && mac.online && mac.caps.binary
    val time = nowMs()
    return if (blob != null && binary) {
        sealBlob(keys.p2m, topic, vault.phoneId, keys.kid, WireCodec.blobHeader(message, time), blob)
    } else {
        val body = if (blob != null && message is UploadChunk) message.copy(data = encodeBase64Url(blob)) else message
        val plain = WireCodec.plain(body, time, (body as? Hello)?.nonce ?: randomMsgId())
        sealMessage(keys.p2m, topic, vault.phoneId, keys.kid, plain, if (binary) WireFormat.BINARY else WireFormat.JSON)
    }
}

internal suspend fun PhoneEngine.send(id: String, message: WireMessage, blob: ByteArray? = null): Int? {
    val mac = current.macs[id] ?: return null
    if (!mac.online && message !is Hello && message !is PairDone && message !is Unpair) return null
    val keys = vault.pairing(id) ?: return null
    val user = topicUser(id) ?: return null
    val topic = topicUp(user, id)
    val payload = sealOutboundPayload(mac, keys, topic, message, blob)
    val directPriority = message !is AssetGet && message !is UploadChunk
    return when {
        keys.isDirect -> sendDirectFrameAsync(id, payload, priority = directPriority)
        directAccel[id]?.connection != null && shouldUseBrokerDirectAccel(message) ->
            sendOverBrokerDirectAccel(id, payload, priority = directPriority)
        else -> mqtt?.publish(topic, payload, priority = message is PushAck || message is PushProbeAck)
    }
}

private suspend fun PhoneEngine.receive(event: MqttEvent.Message) {
    val user = broker?.username ?: return
    val topic = event.topic
    val device = presenceDevice(user, topic)
    if (device != null) {
        if (device !in current.macs || isDirectMac(device)) return
        val value = try {
            WireCodec.json.decodeFromString<Presence>(event.payload.decodeToString())
        } catch (_: IllegalArgumentException) { return }
        if (value.r != "mac") return
        val mac = current.macs.getValue(device)
        if (value.o != 1) peerOffline(device)
        else if (device !in sessions || (!event.retained && !mac.online) ||
            (mac.online && value.e != null && value.e != mac.epoch)
        ) {
            peerOffline(device)
            hello(device)
        }
        return
    }
    val down = topic == topicDown(user, vault.phoneId)
    if (down && linkProbeToken?.contentEquals(event.payload) == true) {
        linkProbeToken = null
        linkProbeTimer?.cancel()
        linkProbeTimer = null
        return
    }
    val frame = try { parseFrame(event.payload) } catch (_: IllegalArgumentException) { return }
    val id = frame.sender
    val attempt = pairing?.takeIf { !it.isDirect }
    if (attempt != null && id == attempt.code.macId && receivePair(attempt, topic, frame, down)) return
    if (!down) return
    val secret = vault.pairing(id) ?: return
    if (secret.isDirect || frame.kid != secret.kid) return
    val opened = try { openMessage(secret.m2p, topic, frame) } catch (_: IllegalArgumentException) { return }
    handleOpenedMacMessage(id, opened, fromBroker = true, wireBytes = event.payload.size)
}

internal suspend fun PhoneEngine.handleOpenedMacMessage(
    id: String,
    opened: OpenedMessage,
    fromBroker: Boolean = false,
    wireBytes: Int = 0,
) {
    val head = opened.head
    val now = nowMs()
    if (head.ts !in now - CLOCK_SKEW_MS..now + CLOCK_SKEW_MS) return
    val blob = (opened as? OpenedMessage.Blob)?.bytes
    if (blob != null) {
        val allowed = when (head.t) {
            WireType.ASSET_CHUNK -> "data" !in head.b.jsonObject
            WireType.HTML_CHUNK, WireType.PREVIEW_DATA -> true
            else -> false
        }
        if (!allowed) return
    }
    val message = try { WireCodec.decode(head) } catch (_: IllegalArgumentException) { return }
    val cutoff = now - DEDUP_WINDOW_SECS * 1000L
    while (received.isNotEmpty() && received.entries.first().value <= cutoff) received.remove(received.keys.first())
    if (received.putIfAbsent(id to head.i, now) != null) return
    if (received.size > DEDUP_WINDOW_COUNT) received.remove(received.keys.first())
    updateMac(id) { it.copy(lastSeenAtMs = now) }
    when (message) {
        is HelloAck -> acknowledgeHello(id, message)
        Unpaired -> removeMac(id, notifyPeer = false)
        is ErrorBody -> when (message.code) {
            "not_paired" -> removeMac(id, notifyPeer = false)
            "not_found" -> send(id, Resync("inbox"))
            "invalid_push_registration" -> {
                sessions[id]?.registering = false
                emit(EngineEvent.Error(message.message ?: message.code, id))
            }
            else -> emit(EngineEvent.Error(message.message ?: message.code, id))
        }
        is PushDeliver -> acceptDelivery(id, message)
        is PushState -> pushState(id, message)
        is Ping -> send(id, Pong(message.t))
        is Pong -> directPeers[id]?.pendingPings?.remove(message.t)?.complete(true)
        is DirectOffer -> onDirectOffer(id, message)
        is MacInfo -> updateInfo(id, message)
        else -> {
            val peer = sessions[id] ?: return
            val mac = current.macs[id] ?: return
            if (!mac.online || peer.deferred) return
            when (message) {
                is TrafficUsage -> if (!isDirectMac(id)) mergeTraffic(id, message)
                is InboxSnapshot, is RequestNew, is RequestFull, is RequestResolved, is AnswerAck,
                is ConfirmAck, is NoteAckBatchAck -> requestMessage(id, peer, message)
                is AssetChunk -> receiveChunk(id, message, blob)
                is HtmlChunk -> receiveHtmlChunk(id, message, blob)
                is AssetError -> failAsset(id, message)
                is AssetLink -> {
                    message.asset?.let { resolvedAssets[id to it.assetId] = it }
                    links.remove(id to message.reqId)?.complete(message.asset)
                }
                is UploadAck -> uploadAck(id, message)
                is PreviewReady -> readyPage(id, message.id)
                is PreviewData -> receivePage(id, message, blob, fromBroker, wireBytes)
                is PreviewEnd -> finishPage(id, message.id)
                is TodoProjects, is ProjectTodos, is TodoAck, is TodoDetail, is TodoChanged -> todoMessage(id, message)
                is SessionHistory -> receiveHistory(id, message)
                is HistoryExchange -> {
                    val read = exchangeReads.remove(id to message.reqId)
                    if (read != null) {
                        message.item?.let { item ->
                            current = current.copy(historyExchanges = current.historyExchanges + (RequestKey(id, message.id) to item))
                        }
                        read.deferred.complete(message.item)
                    }
                }
                else -> agentMessage(id, peer, message)
            }
        }
    }
}
