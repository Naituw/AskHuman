package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.*
import com.naituw.humaninloop.transport.*
import kotlinx.coroutines.*
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import java.io.IOException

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
    if (foreground) loadLocal() else flushTraffic()
    if (!foreground && !current.deliveryMode.persistent) {
        disconnect()
        return
    }
    val client = mqtt
    if (client == null) return connectIfNeeded()
    if (current.connection !is ConnectionState.Connected) return
    client.setProactivePingIntervalSecs(if (foreground) minOf(KEEPALIVE_SECS, keepAlive) else null)
    if (!foreground) {
        publishPresence(true, false)
        suspendViews()
        return
    }
    // The presence is shared. On a warm connection any full handshake is sufficient for catch-up.
    if (current.macs.values.any { it.online && sessions[it.macId]?.deferred == false }) publishPresence(true, true)
    for ((id, mac) in current.macs) {
        val peer = sessions[id]
        if (peer == null || peer.deferred) hello(id)
        else if (mac.online) resumeViews(id)
    }
    // Verify a background-idle socket is not silently half-open after Doze or NAT expiry.
    scope.launch { client.probeAlive(timeoutMs = 6_000L, minIdleMs = 15_000L) }
}

internal fun PhoneEngine.connectIfNeeded() {
    if (!started || mqtt != null || (current.connection as? ConnectionState.Error)?.permanent == true) return
    if (!current.foreground && !current.deliveryMode.persistent) return
    if (current.macs.isEmpty() && pairing == null) return
    val config = broker ?: return
    reconnectJob?.cancel()
    current = current.copy(connection = ConnectionState.Connecting)
    val client = mqttFactory { delta -> post { recordTraffic(config.host, delta) } }
    mqtt = client
    keepAlive = if (current.deliveryMode.persistent) store.preferences.bgKeepAliveSecs else KEEPALIVE_SECS
    val options = MqttConfig(
        config.host, config.port, config.wsPort, config.username, config.password, "ah-" + vault.phoneId,
        keepAliveSecs = keepAlive,
        proactivePingIntervalSecs = if (current.foreground) minOf(KEEPALIVE_SECS, keepAlive) else null,
        willTopic = topicPresence(config.username, vault.phoneId), willPayload = presence(false, false),
        insecureLocal = config.insecureLocal,
        preferredVia = MqttTransportVia.entries.find { it.name == config.lastVia },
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
            val topics = listOfNotNull(
                topicDown(config.username, vault.phoneId), topicPresenceFilter(config.username), pairing?.topic,
            )
            if (!subscribeOrReconnect(topics)) return
            backoff.onConnected()
            mqtt?.setProactivePingIntervalSecs(if (current.foreground) minOf(KEEPALIVE_SECS, keepAlive) else null)
            if (vault.broker != null && pairing == null && config.lastVia != event.via.name) {
                vault.saveBroker(config.copy(lastVia = event.via.name))
            }
            current = current.copy(connection = ConnectionState.Connected(event.via))
            if (!current.foreground) publishPresence(true, false)
            pairing?.let { sendPairRequest(it) }
            for (id in current.macs.keys) hello(id)
        }
        is MqttEvent.Disconnected -> connectionLost(event.reason, event.isPermanentAuthOrQuotaFailure)
        is MqttEvent.PubAck -> {
            probePackets.remove(event.packetId)?.let { vault.removePendingProbeAck(it.macId, it.probeNonce) }
            unregisterPackets.remove(event.packetId)?.let { id ->
                clearPendingUnregister(id)
                if (id !in pushDisabled) registerIfNeeded(id)
            }
        }
        is MqttEvent.Message -> receive(event)
    }
}

private suspend fun PhoneEngine.connectionLost(reason: String, permanent: Boolean = false) {
    disconnect(clean = false)
    if (permanent && pairing != null) endPairing(reason)
    current = current.copy(connection = ConnectionState.Error(reason, permanent))
    val wait = backoff.nextDelayMillis(permanent) ?: return
    reconnectJob = scope.launch {
        delay(wait)
        post { connectIfNeeded() }
    }
}

internal suspend fun PhoneEngine.disconnect(clean: Boolean = true) {
    reconnectJob?.cancel()
    if (clean) backoff.onDisconnected()
    if (clean && current.connection is ConnectionState.Connected) publishPresence(false, false)
    reader?.cancelAndJoin()
    connectionAttempt?.cancelAndJoin()
    if (clean) mqtt?.disconnect() else mqtt?.disconnectImmediately()
    mqtt = null
    flushTraffic()
    presenceFg = null
    probePackets.clear()
    unregisterPackets.clear()
    sessions.clear()
    watchingTodos = null
    historyReads.clear()
    failLinks(null)
    current = current.copy(
        connection = ConnectionState.Disconnected,
        macs = current.macs.mapValues { it.value.offline() },
        watches = current.watches.mapValues { WatchState() },
        todos = current.todos.mapValues { it.value.copy(proxyMacId = null) },
    )
}

private fun MacRuntimeState.offline() = copy(online = false, syncDeferred = false, fullSynced = false)

internal suspend fun PhoneEngine.peerOffline(id: String) {
    sessions.remove(id)
    failLinks(id)
    updateMac(id) { it.offline() }
    current = current.copy(watches = current.watches.mapValues { (key, value) ->
        if (key.macId == id) WatchState() else value
    })
    if (watchingTodos == id) watchingTodos = null
    routeTodos()
}

private fun PhoneEngine.presence(online: Boolean, foreground: Boolean) = WireCodec.json.encodeToString(
    Presence(if (online) 1 else 0, nowMs() / 1000, "phone", fg = if (foreground) 1 else 0),
).encodeToByteArray()

private suspend fun PhoneEngine.publishPresence(online: Boolean, foreground: Boolean) {
    if (online && presenceFg == foreground) return
    val topic = topicPresence(broker!!.username, vault.phoneId)
    if (mqtt?.publish(topic, presence(online, foreground), retain = true, priority = true) != null) {
        presenceFg = foreground
    }
}

internal suspend fun PhoneEngine.hello(id: String) {
    val deferred = !current.foreground
    if (deferred && (!capabilities.bgMqttPush || store.meta(id).cachedCaps?.bgMqttPush == false)) return
    val displayed = if (deferred) store.displayedForHello(id) else null
    val nonce = randomMsgId()
    val hello = with(capabilities) {
        Hello(
            nonce, appVersion, phoneName, platform = "android", deviceIcon = phoneIcon,
            bgMqttPush = bgMqttPush, deferSync = deferred,
            displayedRequestIds = displayed?.displayedRequestIds.orEmpty(),
            displayedOverflow = displayed?.displayedOverflow == true,
            binary = binary, compression = compression, inlineSnapshot = inlineSnapshot, trafficUsage = trafficUsage,
            lifecycleResults = lifecycleResults, leanWatch = leanWatch, leanAgents = leanAgents,
            inlineAssets = inlineAssets, messageRefs = messageRefs, sessionMarks = sessionMarks,
        )
    }
    sessions[id] = PeerSession(nonce, deferred)
    updateMac(id) { it.offline() }
    send(id, hello)
}

private suspend fun PhoneEngine.acknowledgeHello(id: String, ack: HelloAck) {
    val session = sessions[id] ?: return
    val mac = current.macs[id] ?: return
    if (ack.nonce != session.nonce || mac.online || (ack.syncDeferred && !session.deferred)) return
    if (current.foreground && !ack.syncDeferred) publishPresence(true, true)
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
    if (capabilities.trafficUsage && ack.caps.trafficUsage) sendTraffic(id, want = true)
}

internal suspend fun PhoneEngine.send(id: String, message: WireMessage, blob: ByteArray? = null): Int? {
    val mac = current.macs[id] ?: return null
    if (!mac.online && message !is Hello && message !is PairDone && message !is Unpair) return null
    val keys = vault.pairing(id) ?: return null
    val topic = topicUp(broker!!.username, id)
    val binary = capabilities.binary && mac.online && mac.caps.binary
    val time = nowMs()
    val payload = if (blob != null && binary) {
        sealBlob(keys.p2m, topic, vault.phoneId, keys.kid, WireCodec.blobHeader(message, time), blob)
    } else {
        val body = if (blob != null && message is UploadChunk) message.copy(data = encodeBase64Url(blob)) else message
        val plain = WireCodec.plain(body, time, (body as? Hello)?.nonce ?: randomMsgId())
        sealMessage(keys.p2m, topic, vault.phoneId, keys.kid, plain, if (binary) WireFormat.BINARY else WireFormat.JSON)
    }
    return mqtt?.publish(topic, payload, priority = message is PushAck || message is PushProbeAck)
}

private suspend fun PhoneEngine.receive(event: MqttEvent.Message) {
    val user = broker?.username ?: return
    val topic = event.topic
    val device = presenceDevice(user, topic)
    if (device != null) {
        if (device !in current.macs) return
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
    val frame = try { parseFrame(event.payload) } catch (_: IllegalArgumentException) { return }
    val id = frame.sender
    val down = topic == topicDown(user, vault.phoneId)
    val attempt = pairing
    if (attempt != null && id == attempt.code.macId && receivePair(attempt, topic, frame, down)) return
    if (!down) return
    val secret = vault.pairing(id) ?: return
    if (frame.kid != secret.kid) return
    val opened = try { openMessage(secret.m2p, topic, frame) } catch (_: IllegalArgumentException) { return }
    val head = opened.head
    val now = nowMs()
    if (head.ts !in now - CLOCK_SKEW_MS..now + CLOCK_SKEW_MS) return
    val blob = (opened as? OpenedMessage.Blob)?.bytes
    if (blob != null && (head.t != WireType.ASSET_CHUNK || "data" in head.b.jsonObject)) return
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
        is MacInfo -> updateInfo(id, message)
        else -> {
            val peer = sessions[id] ?: return
            val mac = current.macs[id] ?: return
            if (!mac.online || peer.deferred) return
            when (message) {
                is TrafficUsage -> mergeTraffic(id, message)
                is InboxSnapshot, is RequestNew, is RequestFull, is RequestResolved, is AnswerAck,
                is ConfirmAck, is NoteAckBatchAck -> requestMessage(id, peer, message)
                is AssetChunk -> receiveChunk(id, message, blob)
                is AssetError -> failAsset(id, message)
                is AssetLink -> links.remove(id to message.reqId)?.complete(message.asset)
                is UploadAck -> uploadAck(id, message)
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
