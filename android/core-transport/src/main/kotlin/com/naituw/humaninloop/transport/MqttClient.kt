package com.naituw.humaninloop.transport

import com.naituw.humaninloop.protocol.PUBLISH_BURST
import com.naituw.humaninloop.protocol.PUBLISH_RATE_PER_SEC
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import okhttp3.HttpUrl
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.Buffer
import okio.BufferedSource
import okio.ByteString
import okio.ByteString.Companion.toByteString
import okio.Pipe
import okio.buffer
import okio.sink
import okio.source
import java.io.Closeable
import java.io.IOException
import java.net.InetSocketAddress
import java.net.Proxy
import java.net.Socket
import java.util.concurrent.TimeUnit
import javax.net.ssl.SSLSocket
import javax.net.ssl.SSLSocketFactory
import kotlin.math.ceil
import kotlin.random.Random

enum class MqttTransportVia { TLS, WSS, PLAINTEXT_LOOPBACK, DIRECT }

data class MqttConfig(
    val host: String,
    val port: Int,
    val wsPort: Int,
    val username: String,
    val password: String,
    val clientId: String,
    val keepAliveSecs: Int = 60,
    val proactivePingIntervalSecs: Int? = null,
    val willTopic: String? = null,
    val willPayload: ByteArray? = null,
    val insecureLocal: Boolean = false,
    val preferredVia: MqttTransportVia? = null,
) {
    init {
        require(host.isNotBlank() && clientId.isNotEmpty())
        require(port in 0..65535 && wsPort in 0..65535 && (port > 0 || wsPort > 0)) { "Invalid broker ports" }
        require(keepAliveSecs in 1..65535)
        pingInterval(proactivePingIntervalSecs)
        require((willTopic == null) == (willPayload == null)) { "Incomplete will" }
    }

    internal val plaintextAllowed get() = insecureLocal && isLoopbackHost(host)

    // Pin plaintext localhost to loopback independently of DNS and system proxy settings.
    internal val connectHost get() = if (plaintextAllowed && host.equals("localhost", true)) "127.0.0.1" else host

    internal fun pingInterval(seconds: Int?): Int {
        require(seconds == null || seconds in 1..keepAliveSecs) { "Ping interval exceeds CONNECT keep alive" }
        return seconds ?: keepAliveSecs
    }

    internal fun connectPacket() = MqttPacket.Connect(clientId, username, password, keepAliveSecs, willTopic, willPayload)

    override fun toString() = "MqttConfig(…)"
}

fun isLoopbackHost(host: String) = host == "127.0.0.1" || host == "::1" || host.equals("localhost", ignoreCase = true)

private val MqttConfig.rawVia get() =
    if (plaintextAllowed) MqttTransportVia.PLAINTEXT_LOOPBACK else MqttTransportVia.TLS

fun firstVia(config: MqttConfig): MqttTransportVia = when {
    config.port == 0 -> MqttTransportVia.WSS
    config.wsPort == 0 -> config.rawVia
    config.preferredVia == MqttTransportVia.WSS -> MqttTransportVia.WSS
    else -> config.rawVia
}

fun nextVia(config: MqttConfig, current: MqttTransportVia): MqttTransportVia = when {
    current == MqttTransportVia.WSS && config.port > 0 -> config.rawVia
    config.wsPort > 0 -> MqttTransportVia.WSS
    else -> config.rawVia
}

/** The connection owner schedules retries only while online. A permanent refusal latches until reconfiguration. */
class ReconnectPolicy(
    private val random: Random = Random.Default,
    private val nanoTime: () -> Long = System::nanoTime,
) {
    private var connectedAt: Long? = null
    private var baseMillis = 1_000L
    private var halted = false

    fun nextDelayMillis(isPermanentAuthOrQuotaFailure: Boolean = false): Long? {
        onDisconnected()
        if (isPermanentAuthOrQuotaFailure) halted = true
        if (halted) return null
        val delay = (baseMillis * random.nextDouble(0.8, 1.2)).toLong().coerceIn(1_000L, 120_000L)
        baseMillis = minOf(120_000L, baseMillis * 2)
        return delay
    }

    fun onConnected() {
        connectedAt = nanoTime()
    }

    fun onDisconnected() {
        val since = connectedAt ?: return
        connectedAt = null
        if (nanoTime() - since >= TimeUnit.SECONDS.toNanos(30)) baseMillis = 1_000L
    }

    fun onConfigChanged() {
        halted = false
        connectedAt = null
        baseMillis = 1_000L
    }
}

/** One writer reserves slots against a monotonic clock. Each reservation includes earlier outstanding debt. */
class TokenBucket(
    private val rate: Double = PUBLISH_RATE_PER_SEC,
    private val burst: Double = PUBLISH_BURST,
    private val nanoTime: () -> Long = System::nanoTime,
) {
    private var tokens = burst
    private var last = nanoTime()

    fun reserveMillis(): Long {
        val now = nanoTime()
        tokens = minOf(burst, tokens + (now - last) * rate / 1e9) - 1.0
        last = now
        return if (tokens >= 0) 0 else ceil(-tokens * 1000 / rate).toLong()
    }
}

/** Ledger deltas count PUBLISH payload bytes on reception and on the first matching PUBACK. */
data class MqttTraffic(
    val bytesIn: Long = 0,
    val bytesOut: Long = 0,
    val msgsIn: Long = 0,
    val msgsOut: Long = 0,
)

sealed interface MqttEvent {
    data class Connected(val via: MqttTransportVia) : MqttEvent
    class Message(val topic: String, val payload: ByteArray, val retained: Boolean) : MqttEvent
    data class PubAck(val packetId: Int) : MqttEvent
    data class Disconnected(val reason: String, val isPermanentAuthOrQuotaFailure: Boolean = false) : MqttEvent {
        internal constructor(ack: MqttPacket.ConnAck) :
            this("CONNACK ${ack.returnCode}", ack.isPermanentAuthOrQuotaFailure)
    }
}

interface MqttClient {
    /** Ordered, single-consumer stream. A successful connect starts a fresh session without subscriptions. */
    val events: Flow<MqttEvent>
    val lastSuccessfulVia: MqttTransportVia?

    /** One attempt including transport fallback. The outcome is delivered through events. */
    suspend fun connect(config: MqttConfig)
    suspend fun disconnect()
    /** Drop the underlying transport without waiting for graceful DISCONNECT write timeouts. */
    suspend fun disconnectImmediately() = disconnect()
    /** Send PINGREQ when idle for at least [minIdleMs] and fail the session if PINGRESP misses [timeoutMs]. */
    suspend fun probeAlive(timeoutMs: Long = 6_000L, minIdleMs: Long = 0L): Boolean = true

    /** False means the broker refused a filter. A lost session or missing SUBACK throws [IOException]. */
    suspend fun subscribe(filters: List<String>): Boolean
    suspend fun unsubscribe(filters: List<String>): Boolean
    suspend fun subscribe(filter: String): Boolean = subscribe(listOf(filter))
    suspend fun unsubscribe(filter: String): Boolean = unsubscribe(listOf(filter))

    /** Enqueue a QoS 1 publication and return its packet ID, or null if the session cannot accept it. */
    suspend fun publish(topic: String, payload: ByteArray, retain: Boolean = false, priority: Boolean = false): Int?

    /** Wait for this publication's PUBACK without consuming events. A timeout does not retract the publish. */
    suspend fun publishAndAwaitAck(
        topic: String,
        payload: ByteArray,
        retained: Boolean = false,
        priority: Boolean = false,
        timeoutMs: Long = 5_000,
    ): Boolean

    /** Null restores the negotiated keep alive without reconnecting. */
    fun setProactivePingIntervalSecs(seconds: Int?)
}

internal class QueuedPublish(packet: MqttPacket.Publish, val priority: Boolean) {
    val topic = packet.topic
    val bytes = MqttPackets.encode(packet)
}

/** Promote the oldest publish on the first priority topic, preserving FIFO within every topic. */
internal fun List<QueuedPublish>.nextIndex(): Int {
    val urgent = firstOrNull { it.priority } ?: return 0
    return indexOfFirst { it.topic == urgent.topic }
}

private const val CONNECT_TIMEOUT_MS = 8_000L
private const val ACK_TIMEOUT_MS = 10_000L

internal interface MqttLink : Closeable {
    val source: BufferedSource
    fun write(bytes: ByteArray)
}

class RealMqttClient internal constructor(
    private val openLink: suspend (MqttConfig, MqttTransportVia) -> MqttLink,
    private val onTraffic: (MqttTraffic) -> Unit,
    private val elapsedRealtimeMs: () -> Long = { System.nanoTime() / 1_000_000L },
    private val acquireWakeLock: () -> AutoCloseable? = { null },
) : MqttClient {
    constructor(
        onTraffic: (MqttTraffic) -> Unit = {},
        elapsedRealtimeMs: () -> Long = { System.nanoTime() / 1_000_000L },
        acquireWakeLock: () -> AutoCloseable? = { null },
    ) : this(::openBrokerLink, onTraffic, elapsedRealtimeMs, acquireWakeLock)

    private val lifecycle = Mutex()
    private val notifications = Channel<MqttEvent>(Channel.UNLIMITED)
    override val events = notifications.receiveAsFlow()

    @Volatile
    override var lastSuccessfulVia: MqttTransportVia? = null
        private set

    @Volatile
    private var session: Session? = null

    override suspend fun connect(config: MqttConfig) = withContext(Dispatchers.IO) {
        lifecycle.withLock {
            session?.disconnect()
            val connect = MqttPackets.encode(config.connectPacket())
            val first = firstVia(config.copy(preferredVia = config.preferredVia ?: lastSuccessfulVia))
            val last = nextVia(config, first)
            for (via in listOf(first, last).distinct()) {
                var link: MqttLink? = null
                try {
                    link = openLink(config, via)
                    currentCoroutineContext().ensureActive()
                    link.source.timeout().timeout(CONNECT_TIMEOUT_MS, TimeUnit.MILLISECONDS)
                    link.write(connect)
                    val connectTimeMs = elapsedRealtimeMs()
                    val ack = MqttPackets.read(link.source)
                    require(ack is MqttPacket.ConnAck) { "Expected CONNACK" }
                    if (ack.returnCode != 0) {
                        if (!ack.isPermanentAuthOrQuotaFailure && via != last) continue
                        notifications.trySend(MqttEvent.Disconnected(ack))
                        return@withLock
                    }
                    currentCoroutineContext().ensureActive()
                    link.source.timeout().clearTimeout()
                    val connected = Session(config, link, connectTimeMs)
                    link = null // The session owns the link from here on.
                    session = connected
                    lastSuccessfulVia = via
                    notifications.trySend(MqttEvent.Connected(via))
                    connected.start()
                    return@withLock
                } catch (e: CancellationException) {
                    throw e
                } catch (e: Exception) {
                    if (via == last) {
                        notifications.trySend(MqttEvent.Disconnected(e.message ?: "Connection failed"))
                    }
                } finally {
                    link?.close()
                }
            }
        }
    }

    override suspend fun disconnect() {
        withContext(Dispatchers.IO + NonCancellable) {
            lifecycle.withLock { session?.disconnect(clean = true) }
        }
    }

    override suspend fun disconnectImmediately() {
        withContext(Dispatchers.IO + NonCancellable) {
            lifecycle.withLock { session?.disconnect(clean = false) }
        }
    }

    override suspend fun probeAlive(timeoutMs: Long, minIdleMs: Long): Boolean =
        session?.probeAlive(timeoutMs, minIdleMs) ?: false

    override suspend fun publish(topic: String, payload: ByteArray, retain: Boolean, priority: Boolean): Int? =
        session?.enqueue(topic, payload, retain, priority)

    override suspend fun publishAndAwaitAck(
        topic: String,
        payload: ByteArray,
        retained: Boolean,
        priority: Boolean,
        timeoutMs: Long,
    ): Boolean {
        val current = session ?: return false
        return withTimeoutOrNull(timeoutMs) {
            val ack = CompletableDeferred<Boolean>()
            val id = current.enqueue(topic, payload, retained, priority, ack) ?: return@withTimeoutOrNull false
            try {
                ack.await()
            } finally {
                if (!ack.isCompleted) current.stopWaiting(id, ack)
            }
        } ?: false
    }

    override suspend fun subscribe(filters: List<String>): Boolean =
        session?.changeFilters(filters, true) ?: throw IOException("MQTT subscription interrupted")

    override suspend fun unsubscribe(filters: List<String>) = session?.changeFilters(filters, false) ?: false

    override fun setProactivePingIntervalSecs(seconds: Int?) {
        session?.setPingInterval(seconds)
    }

    private class FilterChange(val subscribe: Boolean, val count: Int) {
        val result = CompletableDeferred<Boolean>()
    }

    private inner class Session(
        val config: MqttConfig,
        val link: MqttLink,
        val connectTimeMs: Long,
    ) {
        private val scope = CoroutineScope(Dispatchers.IO)
        private val writes = Mutex()
        private val queue = Channel<QueuedPublish>(Channel.UNLIMITED)
        private val pingIntervals = Channel<Int>(Channel.CONFLATED)
        private val publications = mutableMapOf<Int, Int>()
        private val publishWaiters = mutableMapOf<Int, CompletableDeferred<Boolean>>()
        private val filters = mutableMapOf<Int, FilterChange>()
        private var lastId = 0
        private var closing = false
        private var stopped = false
        private var sentDisconnect = false
        private var pendingPing: CompletableDeferred<Boolean>? = null

        @Volatile
        private var lastReceivedMs = connectTimeMs

        @Volatile
        private var lastPingSentMs = connectTimeMs

        private val writer = task { publishLoop() }

        fun start() {
            task { readLoop() }
            task { pingLoop() }
        }

        private fun task(block: suspend () -> Unit) = scope.launch {
            try {
                block()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                finish(e.message ?: "Connection lost")
            }
        }

        // PUBLISH, SUBSCRIBE and UNSUBSCRIBE share the client's packet identifier space.
        private fun allocateId(): Int? {
            if (stopped || closing || publications.size + filters.size == 65535) return null
            do {
                lastId = lastId % 65535 + 1
            } while (lastId in publications || lastId in filters)
            return lastId
        }

        @Synchronized
        fun enqueue(
            topic: String,
            payload: ByteArray,
            retain: Boolean,
            priority: Boolean,
            ack: CompletableDeferred<Boolean>? = null,
        ): Int? {
            val id = allocateId() ?: return null
            val item = QueuedPublish(MqttPacket.Publish(topic, payload, retain, id), priority)
            publications[id] = payload.size
            if (ack != null) publishWaiters[id] = ack
            queue.trySend(item)
            return id
        }

        @Synchronized
        fun stopWaiting(id: Int, ack: CompletableDeferred<Boolean>) {
            // Keep the ID and byte count until a late PUBACK arrives or the session ends.
            publishWaiters.remove(id, ack)
        }

        private suspend fun publishLoop() {
            val bucket = TokenBucket()
            val pending = mutableListOf<QueuedPublish>()
            for (item in queue) {
                pending.add(item)
                while (pending.isNotEmpty()) {
                    delay(bucket.reserveMillis())
                    // Include priority messages that arrived while waiting for this token.
                    while (true) pending.add(queue.tryReceive().getOrNull() ?: break)
                    write(pending.removeAt(pending.nextIndex()).bytes)
                }
            }
        }

        suspend fun changeFilters(topics: List<String>, subscribe: Boolean): Boolean? {
            val change = FilterChange(subscribe, topics.size)
            val bytes = synchronized(this) {
                val id = allocateId() ?: return null
                val packet = if (subscribe) MqttPacket.Subscribe(id, topics) else MqttPacket.Unsubscribe(id, topics)
                MqttPackets.encode(packet).also { filters[id] = change }
            }
            task { write(bytes) }
            return withTimeoutOrNull(ACK_TIMEOUT_MS) { change.result.await() } ?: run {
                withContext(Dispatchers.IO) { finish("Subscription acknowledgement timed out") }
                null
            }
        }

        private suspend fun write(bytes: ByteArray) = writes.withLock {
            if (!sentDisconnect) link.write(bytes)
        }

        private suspend fun readLoop() {
            while (!link.source.exhausted()) {
                val packet = MqttPackets.read(link.source)
                acquireWakeLock().use {
                    receive(packet)
                    if (packet is MqttPacket.Publish && packet.packetId != null) {
                        write(MqttPackets.encode(MqttPacket.PubAck(packet.packetId)))
                    }
                }
            }
            throw IOException("Broker closed connection")
        }

        @Synchronized
        private fun receive(packet: MqttPacket) {
            if (stopped) return
            lastReceivedMs = elapsedRealtimeMs()
            when (packet) {
                is MqttPacket.Publish -> {
                    onTraffic(MqttTraffic(bytesIn = packet.payload.size.toLong(), msgsIn = 1))
                    notifications.trySend(MqttEvent.Message(packet.topic, packet.payload, packet.retained))
                }
                is MqttPacket.PubAck -> {
                    val size = publications.remove(packet.packetId) ?: return
                    publishWaiters.remove(packet.packetId)?.complete(true)
                    onTraffic(MqttTraffic(bytesOut = size.toLong(), msgsOut = 1))
                    notifications.trySend(MqttEvent.PubAck(packet.packetId))
                }
                is MqttPacket.SubAck -> {
                    val change = filters[packet.packetId] ?: return
                    require(change.subscribe && change.count == packet.returnCodes.size) { "Unexpected SUBACK" }
                    filters.remove(packet.packetId)
                    change.result.complete(packet.returnCodes.all { it <= 1 })
                }
                is MqttPacket.UnsubAck -> {
                    val change = filters[packet.packetId] ?: return
                    require(!change.subscribe) { "Unexpected UNSUBACK" }
                    filters.remove(packet.packetId)
                    change.result.complete(true)
                }
                MqttPacket.PingResp -> {
                    pendingPing?.complete(true)
                    pendingPing = null
                }
                else -> throw IOException("Unexpected MQTT packet from broker")
            }
        }

        fun setPingInterval(seconds: Int?) {
            pingIntervals.trySend(config.pingInterval(seconds))
        }

        suspend fun probeAlive(timeoutMs: Long, minIdleMs: Long): Boolean {
            if (stopped || closing) return false
            val now = elapsedRealtimeMs()
            if (minIdleMs > 0L && now - lastReceivedMs < minIdleMs) return true
            return withContext(Dispatchers.IO) {
                acquireWakeLock().use {
                    val (waiter, shouldSend) = synchronized(this@Session) {
                        if (stopped || closing) return@use false
                        val existing = pendingPing
                        if (existing != null) existing to false
                        else {
                            val created = CompletableDeferred<Boolean>()
                            pendingPing = created
                            lastPingSentMs = elapsedRealtimeMs()
                            created to true
                        }
                    }
                    if (shouldSend) {
                        try {
                            write(MqttPackets.encode(MqttPacket.PingReq))
                        } catch (e: CancellationException) {
                            throw e
                        } catch (e: Exception) {
                            finish(e.message ?: "PINGREQ failed")
                            return@use false
                        }
                    }
                    val ok = withTimeoutOrNull(timeoutMs) { waiter.await() } == true
                    if (!ok && !stopped) {
                        finish("PINGRESP timed out")
                    }
                    ok
                }
            }
        }

        private suspend fun pingLoop() {
            var interval = config.pingInterval(config.proactivePingIntervalSecs)
            while (true) {
                // Measure elapsed time including device sleep so post-wakeup probes fire immediately.
                val lastActivityMs = maxOf(lastPingSentMs, lastReceivedMs)
                val remainingMs = interval * 1000L - (elapsedRealtimeMs() - lastActivityMs)
                val update = if (remainingMs > 0L) {
                    withTimeoutOrNull(remainingMs) { pingIntervals.receive() }
                } else {
                    pingIntervals.tryReceive().getOrNull()
                }
                if (update != null) {
                    interval = update
                    continue
                }
                if (!probeAlive(timeoutMs = ACK_TIMEOUT_MS, minIdleMs = 0L)) return
            }
        }

        suspend fun disconnect(clean: Boolean = true) {
            synchronized(this) {
                if (stopped) return
                closing = true
                queue.close()
            }
            if (clean) {
                try {
                    withTimeoutOrNull(2_000) { writer.join() }
                    writer.cancel()
                    writes.withLock {
                        sentDisconnect = true
                        link.write(MqttPackets.encode(MqttPacket.Disconnect))
                    }
                    // OkHttp queues WebSocket sends. Give the broker time to discard the will before closing.
                    delay(150)
                } catch (_: IOException) {
                    // The broker may already have closed its end.
                }
            } else {
                writer.cancel()
            }
            finish("Closed")
        }

        @Synchronized
        private fun finish(reason: String) {
            if (stopped) return
            stopped = true
            pendingPing?.complete(false)
            pendingPing = null
            scope.cancel()
            for (change in filters.values) {
                if (change.subscribe) change.result.completeExceptionally(IOException(reason))
                else change.result.complete(false)
            }
            publishWaiters.values.forEach { it.complete(false) }
            link.close()
            notifications.trySend(MqttEvent.Disconnected(if (closing) "Closed" else reason))
            session = null
        }
    }
}

private suspend fun openBrokerLink(config: MqttConfig, via: MqttTransportVia): MqttLink {
    if (via == MqttTransportVia.WSS) {
        val client = if (config.plaintextAllowed) webSockets.newBuilder().proxy(Proxy.NO_PROXY).build() else webSockets
        return WebSocketLink().open(config, client)
    }

    val host = config.connectHost
    val raw = Socket(Proxy.NO_PROXY)
    try {
        raw.tcpNoDelay = true
        raw.keepAlive = true
        raw.connect(InetSocketAddress(host, config.port), CONNECT_TIMEOUT_MS.toInt())
        val socket = if (via == MqttTransportVia.PLAINTEXT_LOOPBACK) {
            require(config.plaintextAllowed)
            raw
        } else {
            // A layered socket retains the requested peer name for SNI and certificate verification.
            val factory = SSLSocketFactory.getDefault() as SSLSocketFactory
            val tls = factory.createSocket(raw, host, config.port, true) as SSLSocket
            tls.soTimeout = CONNECT_TIMEOUT_MS.toInt()
            tls.sslParameters = tls.sslParameters.apply { endpointIdentificationAlgorithm = "HTTPS" }
            tls.startHandshake()
            tls.soTimeout = 0
            tls
        }
        return object : MqttLink {
            override val source = socket.source().buffer()
            private val sink = socket.sink().buffer().apply {
                timeout().timeout(ACK_TIMEOUT_MS, TimeUnit.MILLISECONDS)
            }

            override fun write(bytes: ByteArray) {
                sink.write(bytes).flush()
            }

            override fun close() {
                try {
                    socket.close()
                } catch (_: IOException) {
                    // A failed TLS close alert must not replace the original connection failure.
                }
            }
        }
    } catch (e: Exception) {
        raw.close()
        throw e
    }
}

private val webSockets by lazy {
    OkHttpClient.Builder()
        .connectTimeout(CONNECT_TIMEOUT_MS, TimeUnit.MILLISECONDS)
        .followRedirects(false)
        .build()
}

internal class WebSocketLink : WebSocketListener(), MqttLink {
    private val opened = CompletableDeferred<Unit>()
    private val pipe = Pipe(MAX_MQTT_PACKET_BYTES.toLong())
    override val source = pipe.source.buffer()
    private lateinit var socket: WebSocket

    suspend fun open(config: MqttConfig, factory: WebSocket.Factory): MqttLink {
        // OkHttp represents ws/wss requests with the corresponding HTTP upgrade URL.
        val url = HttpUrl.Builder()
            .scheme(if (config.plaintextAllowed) "http" else "https")
            .host(config.connectHost)
            .port(config.wsPort)
            .encodedPath("/mqtt")
            .build()
        val request = Request.Builder().url(url).header("Sec-WebSocket-Protocol", "mqtt").build()
        socket = factory.newWebSocket(request, this)
        try {
            withTimeoutOrNull(CONNECT_TIMEOUT_MS) { opened.await() } ?: throw IOException("WebSocket open timed out")
            return this
        } catch (e: Exception) {
            pipe.cancel()
            socket.cancel()
            throw e
        }
    }

    override fun onOpen(webSocket: WebSocket, response: Response) {
        if (response.header("Sec-WebSocket-Protocol") == "mqtt") {
            opened.complete(Unit)
        } else {
            opened.completeExceptionally(IOException("Missing MQTT WebSocket subprotocol"))
        }
    }

    override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
        // The bounded pipe applies backpressure across partial and coalesced WebSocket messages.
        pipe.sink.write(Buffer().write(bytes), bytes.size.toLong())
    }

    override fun onMessage(webSocket: WebSocket, text: String) {
        webSocket.close(1003, "Expected binary MQTT")
        pipe.cancel()
    }

    override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
        opened.completeExceptionally(t)
        pipe.sink.close()
    }

    override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
        webSocket.close(1000, null)
        pipe.sink.close()
    }

    override fun write(bytes: ByteArray) {
        if (!socket.send(bytes.toByteString())) throw IOException("WebSocket send failed")
    }

    override fun close() {
        pipe.cancel()
        socket.close(1000, null)
    }
}
