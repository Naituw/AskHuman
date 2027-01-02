package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.*
import com.naituw.humaninloop.transport.*
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.*
import java.io.IOException
import java.util.concurrent.ConcurrentHashMap

internal const val COMPUTER_OFFLINE = "Device offline"

/**
 * Only the mailbox consumer mutates the session. Network callbacks, timers and UI calls all enter here.
 * [onNotificationEvent] returns true after posting or cancelling a delivery. False leaves it eligible
 * for redelivery. Local changes and inbox reconciliation ignore the return value.
 */
class PhoneEngine(
    internal val vault: Vault,
    internal val store: LocalStore,
    internal val mqttFactory: ((MqttTraffic) -> Unit) -> MqttClient = { RealMqttClient(it) },
    internal val appVersion: String = "1.0",
    private val deviceName: String = "Android",
    private val deviceIcon: String = DeviceIcon.ANDROID_PHONE.id,
    internal val capabilities: FeatureCapabilities = FeatureCapabilities.FULL,
    dispatcher: CoroutineDispatcher = Dispatchers.IO,
    internal val nowMs: () -> Long = System::currentTimeMillis,
    internal val elapsedRealtimeMs: () -> Long = { System.nanoTime() / 1_000_000L },
    internal val directDialer: DirectDialer = RealDirectDialer(elapsedRealtimeMs = elapsedRealtimeMs),
    internal val directBrowser: DirectBrowser = NoOpDirectBrowser,
    internal val allowDirectLoopback: Boolean = false,
    internal val autoDirectAcceleration: Boolean = true,
    internal val onProbeStarted: ((String, PushProbe) -> Unit)? = null,
    private val onPushDisabled: suspend () -> Unit = {},
    private val onUnifiedPushDisabled: suspend () -> Unit = {},
    internal val notificationLock: Any = Any(),
    internal val onNotificationEvent: ((EngineEvent) -> Boolean)? = null,
) : BackendOperations() {
    private val snapshots = MutableStateFlow(EngineState())
    private val notifications = MutableSharedFlow<EngineEvent>(extraBufferCapacity = 64)
    override val state = snapshots.asStateFlow()
    override val events = notifications.asSharedFlow()
    internal var current = snapshots.value

    internal val scope = CoroutineScope(SupervisorJob() + dispatcher)
    private val mailbox = Channel<suspend () -> Unit>(Channel.UNLIMITED)
    private val actor = scope.launch {
        for (action in mailbox) {
            try {
                action()
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                emit(EngineEvent.Error("Could not process the incoming update"))
            }
            snapshots.value = current
        }
    }

    internal fun post(action: suspend () -> Unit) {
        mailbox.trySend(action)
    }

    internal suspend fun <T> command(action: suspend () -> T): T {
        val reply = CompletableDeferred<T>()
        mailbox.send {
            val result = runCatching { action() }
            snapshots.value = current
            reply.completeWith(result)
        }
        return reply.await()
    }

    internal suspend fun emit(event: EngineEvent) = notifications.emit(event)

    /** Local changes and authoritative snapshots do not depend on notification permissions. */
    internal suspend fun emitTrayChange(event: EngineEvent, updateStore: () -> Unit = {}) {
        synchronized(notificationLock) {
            updateStore()
            onNotificationEvent?.invoke(event)
        }
        emit(event)
    }

    internal var started = false
    internal var mqtt: MqttClient? = null
    internal var brokerConnection: ConnectionState = ConnectionState.Disconnected
    internal var reader: Job? = null
    internal var connectionAttempt: Job? = null
    internal val backoff = ReconnectPolicy()
    internal var reconnectJob: Job? = null
    internal val directPeers = mutableMapOf<String, DirectPeerRuntime>()
    internal val directAccel = mutableMapOf<String, DirectAccelRuntime>()
    internal val directAccelUnreachable = mutableSetOf<String>()
    internal val pages = mutableMapOf<String, PageSession>()
    internal val previewBrokerBucket = BrokerRateBucket(nowMs)
    internal val resolvedAssets = mutableMapOf<Pair<String, String>, AssetRef>()
    internal var lastNetworkPath: Pair<Boolean, String>? = null
    internal var linkProbeToken: ByteArray? = null
    internal var linkProbeTimer: Job? = null
    internal val lastRepairAt = mutableMapOf<String, Long>()
    internal val discoveredServices = mutableMapOf<String, DiscoveredDirectService>()
    internal var directBrowserJob: Job? = null
    internal var nextDirectPacketId = -1
    internal var trafficCheckpoint: Job? = null
    internal var unflushedBytes = 0L
    internal var keepAlive = KEEPALIVE_SECS
    internal var presenceFg: Boolean? = null
    internal var pairing: PairAttempt? = null
    internal var pairingTimer: Job? = null
    internal val broker get() = pairing?.broker ?: vault.broker
    internal val phoneName get() = store.preferences.phoneName.ifBlank { deviceName }
    internal val phoneIcon get() = DeviceIcon.normalize(store.preferences.phoneIcon)?.id ?: deviceIcon
    internal val sessions = mutableMapOf<String, PeerSession>()
    internal val received = linkedMapOf<Pair<String, String>, Long>()
    internal val requests = linkedMapOf<RequestKey, CachedRequest>()
    internal val drafts = mutableSetOf<RequestKey>()
    // Keep PushDecryptor's sender, freshness and event ID checks, deferring the receipt until presentation.
    internal val pushInspector = PushDecryptor(vault, object : LocalStore by store {
        override fun recordPush(macId: String, plain: PushPlain, collapseId: String?, nowMs: Long) =
            store.checkPush(macId, plain, collapseId, nowMs)
    }, nowMs)
    internal val probeWindows = mutableMapOf<String, ProbeWindow>()
    internal val probePackets = mutableMapOf<Int, PendingProbeAck>()
    internal val unregisterPackets = mutableMapOf<Int, String>()
    internal val pushDisabled = mutableSetOf<String>()
    internal val downloads = mutableMapOf<AssetKey, Download>()
    // A cancellation can overtake a queued staging or resume command.
    internal val cancelledUploads = ConcurrentHashMap.newKeySet<Pair<String, String>>()
    internal val uploadBytes = mutableMapOf<String, ByteArray>()
    internal data class ExchangeRead(val requestId: String, val deferred: CompletableDeferred<SessionExchange?>)
    internal val links = mutableMapOf<Pair<String, String>, CompletableDeferred<AssetRef?>>()
    internal val exchangeReads = mutableMapOf<Pair<String, String>, ExchangeRead>()
    internal val historyReads = mutableMapOf<String, HistoryRead>()
    internal val taskOwners = mutableMapOf<String, String>()
    internal var watchingTodos: String? = null
    internal var todosRequested = false
    internal var localLoaded = false

    internal fun updateMac(macId: String, update: (MacRuntimeState) -> MacRuntimeState) {
        val mac = current.macs[macId] ?: return
        current = current.copy(macs = current.macs + (macId to update(mac)))
    }

    override suspend fun start() = command {
        if (!started) {
            pushDisabled.addAll(store.preferences.pendingPushUnregisterMacIds)
            val macs = vault.pairings.mapValues { (_, secret) -> restoredMac(secret) }
            current = current.copy(
                deliveryMode = store.preferences.deliveryMode, macs = macs,
                follows = macs.mapValues { store.meta(it.key).follow.toSet() },
                trafficLedger = store.trafficLedger(),
            )
            updateTrafficReminder()
            if (current.foreground) loadLocal()
            started = true
            connectIfNeeded()
            startDirectPeers()
        }
    }

    override suspend fun setForeground(foreground: Boolean) = command { changeForeground(foreground) }

    override suspend fun reconnect() = command {
        directAccelUnreachable.clear()
        dropAllBrokerDirectAccel(notifyMac = false)
        disconnect(clean = true)
        stopAllDirectPeers(resetBackoff = true)
        backoff.onConfigChanged()
        connectIfNeeded()
        startDirectPeers(resetBackoff = true)
    }

    override suspend fun reconnectUngracefully() = command {
        directAccelUnreachable.clear()
        dropAllBrokerDirectAccel(notifyMac = false)
        disconnect(clean = false)
        stopAllDirectPeers(resetBackoff = true)
        backoff.onConfigChanged()
        connectIfNeeded()
        startDirectPeers(resetBackoff = true)
    }

    override suspend fun probeConnection(timeoutMs: Long, minIdleMs: Long): Boolean {
        val (client, direct) = command {
            val mqttClient = mqtt.takeIf { brokerConnection is ConnectionState.Connected }
            mqttClient to startDirectProbes(minIdleMs = minIdleMs)
        }
        val (hasDirect, directHandles) = direct
        if (client == null && !hasDirect) return false
        val mqttOk = if (client != null) client.probeAlive(timeoutMs = timeoutMs, minIdleMs = minIdleMs) else true
        val directOk = if (directHandles.isNotEmpty()) awaitDirectProbes(directHandles, timeoutMs = timeoutMs) else true
        return mqttOk && directOk
    }

    override suspend fun onNetworkPathChanged(satisfied: Boolean, interfaceFingerprint: String) =
        command { handleNetworkPathChanged(satisfied, interfaceFingerprint) }

    override suspend fun checkLink(macId: String) =
        command { handleCheckLink(macId) }

    override suspend fun openLocalPreview(macId: String, broker: Boolean): LocalPreviewChannel =
        openLocalPreviewImpl(macId, broker)

    override suspend fun setDeliveryMode(mode: DeliveryMode) {
        val (disabledFcm, disabledUnified) = command {
            val previous = current.deliveryMode
            if (previous == mode) return@command false to false
            val disablingFcm = previous.fcm && !mode.fcm
            val disablingUnified = previous.unifiedPush && !mode.unifiedPush
            if (disablingFcm) disablePush(null, provider = "fcm")
            if (disablingUnified) disablePush(null, provider = "unifiedpush")
            store.preferences = store.preferences.copy(deliveryMode = mode)
            current = current.copy(deliveryMode = mode)
            if ((!previous.fcm && mode.fcm) || (!previous.unifiedPush && mode.unifiedPush)) {
                pushDisabled.clear()
            }
            if (previous.persistent != mode.persistent) {
                disconnect()
                if (!current.foreground) {
                    if (mode.persistent) startDirectPeers(resetBackoff = true)
                    else stopAllDirectPeers(resetBackoff = true)
                } else {
                    for (id in current.macs.keys.toList()) {
                        if (isDirectMac(id) && directPeers[id]?.connection != null) hello(id)
                    }
                }
            }
            if ((mode.fcm && !previous.fcm) || (mode.unifiedPush && !previous.unifiedPush)) {
                current.macs.keys.forEach { registerIfNeeded(it) }
            }
            connectIfNeeded()
            startDirectPeers()
            disablingFcm to disablingUnified
        }
        // Registration holds the transport mutex while submitting its handle to this actor.
        if (disabledFcm) onPushDisabled()
        if (disabledUnified) onUnifiedPushDisabled()
    }

    override suspend fun shutdown() {
        command {
            started = false
            finishAllPages()
            linkProbeTimer?.cancel()
            linkProbeTimer = null
            linkProbeToken = null
            dropAllBrokerDirectAccel(notifyMac = false)
            disconnect()
            stopAllDirectPeers()
            failTransfers(null)
            // Include traffic callbacks queued by the final presence publication.
            post { flushTraffic() }
            mailbox.close()
        }
        actor.join()
        scope.cancel()
    }

    override suspend fun startPairing(pairCodeRaw: String) = command { beginPairing(pairCodeRaw) }
    override suspend fun cancelPairing() = command { endPairing(null) }
    override suspend fun unpairMac(macId: String) = command { removeMac(macId, notifyPeer = true) }
    override suspend fun forgetAll() = command {
        endPairing(null)
        finishAllPages()
        resolvedAssets.clear()
        for (id in current.macs.keys.toList()) removeMac(id, notifyPeer = true, forgettingAll = true)
        dropAllBrokerDirectAccel(notifyMac = false)
        directAccelUnreachable.clear()
        stopAllDirectPeers()
        vault.forgetAll()
        store.clearHistory()
        store.clearAssets()
        store.saveTrafficLedger(TrafficLedger())
        brokerConnection = ConnectionState.Disconnected
        current = EngineState(foreground = current.foreground, deliveryMode = current.deliveryMode)
        emitTrayChange(EngineEvent.MacUnpaired(null))
    }

    override suspend fun setMacAlias(macId: String, alias: String?) = command {
        val name = alias?.trim()?.ifBlank { null }
        store.saveMeta(macId, store.meta(macId).copy(aliasName = name))
        updateMac(macId) { it.copy(aliasName = name) }
    }

    override suspend fun setMacIcon(macId: String, icon: String?) = command {
        val normalized = DeviceIcon.normalize(icon)?.id
        val meta = store.meta(macId).copy(iconOverride = normalized)
        store.saveMeta(macId, meta)
        updateMac(macId) { it.copy(icon = normalized ?: meta.macIcon ?: vault.pairing(macId)?.macIcon) }
    }

    override suspend fun openRequest(macId: String, requestId: String) = command {
        val key = RequestKey(macId, requestId)
        if (current.activeRequest != key) exitRequest()
        current = current.copy(activeRequest = key)
        seeRequest(key, open = true)
    }
    override suspend fun closeRequest() = command { exitRequest() }
    override suspend fun markSeen(macId: String, requestId: String) = command { seeRequest(RequestKey(macId, requestId)) }
    override suspend fun dismissOfflineRequest(macId: String, requestId: String) = command {
        val key = RequestKey(macId, requestId)
        if (current.macs[macId]?.online == false) {
            requests[key]?.let { cache(it.copy(removedForNow = true)) }
            if (current.activeRequest == key) exitRequest()
            refreshInbox()
        }
    }

    override suspend fun saveDraft(macId: String, requestId: String, draft: Draft) = command {
        store.saveDraft(macId, requestId, draft)
        val key = RequestKey(macId, requestId)
        if (draft.isEmpty) drafts.remove(key) else drafts.add(key)
        refreshInbox()
    }
    override suspend fun loadDraft(macId: String, requestId: String) = command { store.draft(macId, requestId) }

    override suspend fun submit(macId: String, message: WireMessage) = command {
        when (message) {
            is AnswerSubmit, is NoteAckBatch, is ConfirmDecide, is TaskCreate, is SessionEdit -> enqueue(macId, message)
            else -> agentCommand(macId, message)
        }
    }

    override suspend fun retrySubmission(clientMsgId: String) = command {
        val item = current.outbox.first { it.clientMsgId == clientMsgId }
        retry(item)
    }
    override suspend fun discardSubmission(clientMsgId: String) = command { discardOutboxItem(clientMsgId) }

    override suspend fun fetchAsset(macId: String, assetId: String, variant: String?): ByteArray {
        val key = AssetKey(macId, assetId, variant?.takeUnless { it == "original" })
        return command { beginDownload(key) }.await()
    }

    override suspend fun fetchAttachmentLink(macId: String, assetId: String, refKey: String, image: Boolean): AssetRef? {
        val read = AssetLinkGet(randomMsgId(), assetId, refKey, image)
        val key = macId to read.reqId
        val response = command {
            check(send(macId, read) != null) { COMPUTER_OFFLINE }
            CompletableDeferred<AssetRef?>().also { links[key] = it }
        }
        return try {
            withTimeout(10_000) { response.await() }
        } catch (timeout: TimeoutCancellationException) {
            currentCoroutineContext().ensureActive()
            throw IOException("Request timed out", timeout)
        } finally {
            post { links.remove(key) }
        }
    }

    override suspend fun stageUpload(
        macId: String, fileName: String, mime: String, bytes: ByteArray, scope: UploadScope?,
    ): String {
        val id = randomDeviceId()
        val caller = currentCoroutineContext()
        val staged = try {
            command {
                caller.ensureActive()
                beginUpload(macId, id, fileName, mime, bytes, scope)
            }
        } catch (cancelled: CancellationException) {
            post { removeUpload(macId, id) }
            throw cancelled
        }
        // Do not make the bytes available to replay until the caller has received the staging reply.
        post { activateUpload(macId, id, staged) }
        return id
    }

    override suspend fun cancelUpload(macId: String, uploadId: String) {
        cancelledUploads.add(macId to uploadId)
        command {
            cancelledUploads.remove(macId to uploadId)
            removeUpload(macId, uploadId)
        }
    }

    override suspend fun registerPushHandle(
        provider: String, handle: String, env: String, expiresAtSec: Long, tokenDigest: String, relayUrl: String,
        force: Boolean, targetMacId: String?, p256dh: String?, auth: String?,
    ) = command { registerHandle(provider, handle, env, expiresAtSec, tokenDigest, relayUrl, force, targetMacId, p256dh, auth) }
    override suspend fun unregisterPush(macId: String?) {
        val (disabledFcm, disabledUnified) = command {
            val fcm = current.deliveryMode.fcm
            val unified = current.deliveryMode.unifiedPush
            disablePush(macId)
            fcm to unified
        }
        if (macId == null) {
            if (disabledFcm) onPushDisabled()
            if (disabledUnified) onUnifiedPushDisabled()
        }
    }
    override suspend fun startFcmProbe(macId: String, delaySecs: Int) = command { probe(macId, delaySecs) }
    override suspend fun onIncomingPushDeliver(macId: String, deliver: PushDeliver) =
        command { acceptDelivery(macId, deliver) }
    override suspend fun flushPendingProbeAcks() = command { flushProbes() }

    override suspend fun selectTodoSource(source: TodoSource) = command {
        current = current.copy(todoSource = source)
        requestTodos()
    }
    override suspend fun refreshTodos() = command { requestTodos() }
    override suspend fun todo(message: WireMessage) = command {
        val id = checkNotNull(current.selectedTodos.proxyMacId) { "No online todo source" }
        check(send(id, message) != null) { COMPUTER_OFFLINE }
    }

    override suspend fun fetchSessionHistory(macId: String, agentKey: String, beforeId: String?) =
        command { readHistory(AgentKey(macId, agentKey), beforeId, titlesOnly = false) }
    override suspend fun fetchHistoryExchange(macId: String, requestId: String): SessionExchange? {
        val (key, response) = command {
            val mac = current.macs[macId]
            check(mac != null && mac.online && !mac.syncDeferred) { COMPUTER_OFFLINE }
            check(mac.caps.sessionHistory) { "Session history unavailable" }
            val read = HistoryExchangeGet(
                randomMsgId(),
                requestId,
                inlineAssets = mac.caps.inlineAssets,
                refs = mac.caps.messageRefs,
                agentRefs = mac.caps.agentRefs,
            )
            check(send(macId, read) != null) { COMPUTER_OFFLINE }
            val k = macId to read.reqId
            val deferred = CompletableDeferred<SessionExchange?>()
            exchangeReads[k] = ExchangeRead(requestId, deferred)
            k to deferred
        }
        return try {
            withTimeout(10_000) { response.await() }
        } catch (timeout: TimeoutCancellationException) {
            currentCoroutineContext().ensureActive()
            throw IOException("Request timed out", timeout)
        } finally {
            post { exchangeReads.remove(key) }
        }
    }
    override suspend fun fetchSessionTitleHistory(macId: String, agentKey: String) =
        command { readHistory(AgentKey(macId, agentKey), null, titlesOnly = true) }
    override suspend fun deleteLocalHistory(id: String) = command {
        val removed = current.history.find { it.id == id }
        if (removed != null) {
            for (key in exchangeReads.keys.filter { it.first == removed.macId && exchangeReads[it]?.requestId == removed.request.id }) {
                exchangeReads.remove(key)?.deferred?.complete(null)
            }
        }
        store.removeHistory(id)
        current = current.copy(
            history = store.history(),
            historyExchanges = if (removed != null) {
                current.historyExchanges - RequestKey(removed.macId, removed.request.id)
            } else current.historyExchanges,
        )
    }
    override suspend fun clearLocalHistory() = command {
        for (key in exchangeReads.keys.toList()) {
            exchangeReads.remove(key)?.deferred?.complete(null)
        }
        store.clearHistory()
        historyReads.clear()
        current = current.copy(
            history = emptyList(),
            titleTimelines = emptyList(),
            sessionHistory = emptyMap(),
            historyExchanges = emptyMap(),
        )
    }
}
