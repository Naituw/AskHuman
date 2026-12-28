package com.naituw.humaninloop.transport

import com.naituw.humaninloop.protocol.DirectOffer
import com.naituw.humaninloop.protocol.KEY_BYTES
import com.naituw.humaninloop.protocol.MAX_ENVELOPE_BYTES
import com.naituw.humaninloop.protocol.NONCE_BYTES
import com.naituw.humaninloop.protocol.TAG_BYTES
import com.naituw.humaninloop.protocol.aeadOpen
import com.naituw.humaninloop.protocol.aeadSeal
import com.naituw.humaninloop.protocol.decodeBase64Url
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.Closeable
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.EOFException
import java.io.IOException
import java.net.InetSocketAddress
import java.net.Proxy
import java.net.Socket
import java.net.SocketTimeoutException
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

const val DIRECT_FOREGROUND_KEEPALIVE_MS = 10_000L
const val DIRECT_FOREGROUND_READ_TIMEOUT_MS = 25_000L
const val DIRECT_BACKGROUND_KEEPALIVE_MS = 120_000L
const val DIRECT_BACKGROUND_READ_TIMEOUT_MS = 360_000L
const val DIRECT_CONNECT_TIMEOUT_MS = 5_000L

data class DiscoveredDirectService(
    val macId: String,
    val host: String,
    val port: Int,
)

interface DirectBrowser {
    fun browse(): Flow<Map<String, DiscoveredDirectService>>
}

object NoOpDirectBrowser : DirectBrowser {
    override fun browse(): Flow<Map<String, DiscoveredDirectService>> = emptyFlow()
}

sealed interface DirectDialTarget {
    val host: String
    val port: Int

    data class Discovered(override val host: String, override val port: Int) : DirectDialTarget
    data class FixedHost(override val host: String, override val port: Int) : DirectDialTarget
    data class Host(override val host: String, override val port: Int) : DirectDialTarget
}

fun directDialTargets(
    port: Int,
    fixedHost: String?,
    hosts: List<String>,
    discovered: DiscoveredDirectService? = null,
): List<DirectDialTarget> = buildList {
    if (discovered != null && discovered.host.isNotBlank() && discovered.port in 1..65535) {
        add(DirectDialTarget.Discovered(discovered.host.trim(), discovered.port))
    }
    val fixed = fixedHost?.trim()?.takeIf { it.isNotEmpty() }
    if (fixed != null && port in 1..65535) {
        add(DirectDialTarget.FixedHost(fixed, port))
    }
    if (port in 1..65535) {
        for (raw in hosts) {
            val host = raw.trim()
            if (host.isNotEmpty()) add(DirectDialTarget.Host(host, port))
        }
    }
}.distinct()

fun isValidDirectTarget(target: DirectDialTarget, allowLoopback: Boolean = false): Boolean {
    if (target.port !in 1..65535) return false
    return when (target) {
        is DirectDialTarget.Discovered, is DirectDialTarget.FixedHost ->
            isAllowedFixedHost(target.host, allowLoopback)
        is DirectDialTarget.Host ->
            isAllowedDirectHost(target.host, allowLoopback)
    }
}

fun isAllowedDirectHost(host: String, allowLoopback: Boolean = false): Boolean {
    parseStrictIpv4(host)?.let { bytes ->
        val b0 = bytes[0].toInt() and 0xff
        val b1 = bytes[1].toInt() and 0xff
        return when {
            b0 == 10 -> true
            b0 == 172 && b1 in 16..31 -> true
            b0 == 192 && b1 == 168 -> true
            b0 == 169 && b1 == 254 -> true
            b0 == 100 && b1 in 64..127 -> true
            b0 == 127 -> allowLoopback
            else -> false
        }
    }
    parseStrictIpv6(host)?.let { bytes ->
        ipv4MappedBytes(bytes)?.let { mapped ->
            val b0 = mapped[0].toInt() and 0xff
            val b1 = mapped[1].toInt() and 0xff
            return when {
                b0 == 10 -> true
                b0 == 172 && b1 in 16..31 -> true
                b0 == 192 && b1 == 168 -> true
                b0 == 169 && b1 == 254 -> true
                b0 == 100 && b1 in 64..127 -> true
                b0 == 127 -> allowLoopback
                else -> false
            }
        }
        val b0 = bytes[0].toInt() and 0xff
        return (b0 and 0xfe) == 0xfc || (allowLoopback && isIpv6Loopback(bytes))
    }
    return false
}

fun isAllowedFixedHost(host: String, allowLoopback: Boolean = false): Boolean {
    val trimmed = host.trim()
    if (trimmed.isEmpty()) return false
    parseStrictIpv4(trimmed)?.let { return isValidFixedIpv4(it, allowLoopback) }
    parseStrictIpv6(trimmed)?.let { bytes ->
        ipv4MappedBytes(bytes)?.let { return isValidFixedIpv4(it, allowLoopback) }
        val nonZero = bytes.any { it != 0.toByte() }
        val multicast = (bytes[0].toInt() and 0xff) == 0xff
        return nonZero && !multicast && (allowLoopback || !isIpv6Loopback(bytes))
    }
    // Reject bracketed or colon-containing malformed IP literals from slipping into DNS validation.
    if (':' in trimmed || '[' in trimmed || ']' in trimmed) return false
    return isValidDnsName(trimmed)
}

private fun isValidFixedIpv4(bytes: ByteArray, allowLoopback: Boolean): Boolean {
    val first = bytes[0].toInt() and 0xff
    val nonZero = bytes.any { it != 0.toByte() }
    return nonZero && first !in 224..239 && (allowLoopback || first != 127)
}

private fun isValidDnsName(host: String): Boolean {
    val name = if (host.endsWith('.')) host.dropLast(1) else host
    if (name.isEmpty() || name.length > 253) return false
    if (!name.any { it in 'a'..'z' || it in 'A'..'Z' }) return false
    return name.split('.').all { label ->
        label.length in 1..63 &&
            label.first() != '-' &&
            label.last() != '-' &&
            label.all { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' || it == '-' }
    }
}

private fun parseStrictIpv4(text: String): ByteArray? {
    val parts = text.split('.')
    if (parts.size != 4) return null
    val out = ByteArray(4)
    for (i in 0 until 4) {
        val part = parts[i]
        if (part.isEmpty() || part.length > 3 || (part.length > 1 && part[0] == '0')) return null
        if (!part.all { it in '0'..'9' }) return null
        val value = part.toInt()
        if (value !in 0..255) return null
        out[i] = value.toByte()
    }
    return out
}

private fun parseStrictIpv6(raw: String): ByteArray? {
    val text = if (raw.startsWith('[') && raw.endsWith(']')) raw.substring(1, raw.length - 1) else raw
    if (':' !in text || '%' in text) return null
    val halves = text.split("::")
    if (halves.size > 2) return null

    fun parseGroups(segment: String): List<Int>? {
        if (segment.isEmpty()) return emptyList()
        val tokens = segment.split(':')
        val groups = mutableListOf<Int>()
        for ((index, token) in tokens.withIndex()) {
            if ('.' in token) {
                if (index != tokens.lastIndex) return null
                val ipv4 = parseStrictIpv4(token) ?: return null
                groups.add(((ipv4[0].toInt() and 0xff) shl 8) or (ipv4[1].toInt() and 0xff))
                groups.add(((ipv4[2].toInt() and 0xff) shl 8) or (ipv4[3].toInt() and 0xff))
            } else {
                if (token.length !in 1..4 || !token.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' }) {
                    return null
                }
                groups.add(token.toInt(16))
            }
        }
        return groups
    }

    val left = parseGroups(halves[0]) ?: return null
    val groups = if (halves.size == 1) {
        if (left.size != 8) return null
        left
    } else {
        val right = parseGroups(halves[1]) ?: return null
        val missing = 8 - left.size - right.size
        if (missing < 1) return null
        left + List(missing) { 0 } + right
    }
    val out = ByteArray(16)
    for (i in 0 until 8) {
        out[i * 2] = (groups[i] ushr 8).toByte()
        out[i * 2 + 1] = (groups[i] and 0xff).toByte()
    }
    return out
}

private fun ipv4MappedBytes(ipv6: ByteArray): ByteArray? {
    for (i in 0 until 10) if (ipv6[i] != 0.toByte()) return null
    if ((ipv6[10].toInt() and 0xff) != 0xff || (ipv6[11].toInt() and 0xff) != 0xff) return null
    return ipv6.copyOfRange(12, 16)
}

private fun isIpv6Loopback(bytes: ByteArray): Boolean {
    for (i in 0 until 15) if (bytes[i] != 0.toByte()) return false
    return bytes[15] == 1.toByte()
}

interface DirectConnection : Closeable {
    val target: DirectDialTarget
    val lastReceivedElapsedMs: Long

    /** Blocks for the next non-empty length-prefixed frame, or returns null on clean EOF. */
    suspend fun readFrame(): ByteArray?

    /** Sends one length-prefixed frame through the prioritized writer and waits until flushed. */
    suspend fun sendFrame(frame: ByteArray, priority: Boolean = false)

    /** Adjusts keepalive and idle read timeouts between interactive foreground and Doze-safe background. */
    fun setBackgroundKeepalive(background: Boolean)

    override fun close()
}

data class DirectDialResult(
    val connection: DirectConnection,
    val target: DirectDialTarget,
)

interface DirectDialer {
    suspend fun dial(targets: List<DirectDialTarget>, allowLoopback: Boolean = false): DirectDialResult?

    /** Connects to a broker-negotiated [DirectOffer] with mutual ChaCha20-Poly1305 proof handshake. */
    suspend fun dialOffer(offer: DirectOffer, allowLoopback: Boolean = false): DirectDialResult? = null
}

class RealDirectConnection(
    private val socket: Socket,
    override val target: DirectDialTarget,
    private val elapsedRealtimeMs: () -> Long = { System.nanoTime() / 1_000_000L },
    private val acquireWakeLock: () -> AutoCloseable? = { null },
    private val foregroundKeepaliveMs: Long = DIRECT_FOREGROUND_KEEPALIVE_MS,
    private val foregroundReadTimeoutMs: Long = DIRECT_FOREGROUND_READ_TIMEOUT_MS,
    private val backgroundKeepaliveMs: Long = DIRECT_BACKGROUND_KEEPALIVE_MS,
    private val backgroundReadTimeoutMs: Long = DIRECT_BACKGROUND_READ_TIMEOUT_MS,
) : DirectConnection {
    private class PendingWrite(val frame: ByteArray, val done: CompletableDeferred<Unit>)

    private val input = DataInputStream(BufferedInputStream(socket.getInputStream()))
    private val output = DataOutputStream(BufferedOutputStream(socket.getOutputStream()))
    private val queueLock = Any()
    private val high = ArrayDeque<PendingWrite>()
    private val bulk = ArrayDeque<PendingWrite>()
    private var inFlight: PendingWrite? = null
    private val wakeWriter = Channel<Unit>(Channel.CONFLATED)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val closed = AtomicBoolean(false)

    @Volatile
    private var backgroundMode = false

    @Volatile
    override var lastReceivedElapsedMs: Long = elapsedRealtimeMs()
        private set

    @Volatile
    private var lastWriteElapsedMs: Long = elapsedRealtimeMs()

    private val keepaliveMs: Long
        get() = if (backgroundMode) backgroundKeepaliveMs else foregroundKeepaliveMs

    private val readTimeoutMs: Long
        get() = if (backgroundMode) backgroundReadTimeoutMs else foregroundReadTimeoutMs

    init {
        socket.tcpNoDelay = true
        socket.keepAlive = true
        socket.soTimeout = foregroundReadTimeoutMs.toInt()
        scope.launch { writeLoop() }
    }

    override fun setBackgroundKeepalive(background: Boolean) {
        if (backgroundMode == background) return
        backgroundMode = background
        runCatching { socket.soTimeout = readTimeoutMs.toInt() }
        wakeWriter.trySend(Unit)
    }

    override suspend fun readFrame(): ByteArray? = withContext(Dispatchers.IO) {
        while (!closed.get()) {
            try {
                val length = input.readInt()
                lastReceivedElapsedMs = elapsedRealtimeMs()
                if (length == 0) continue
                if (length < 0 || length > MAX_ENVELOPE_BYTES) {
                    throw IOException("Direct frame length out of bounds: $length")
                }
                val bytes = ByteArray(length)
                readExact(bytes)
                lastReceivedElapsedMs = elapsedRealtimeMs()
                return@withContext bytes
            } catch (_: EOFException) {
                return@withContext null
            } catch (timeout: SocketTimeoutException) {
                if (closed.get()) return@withContext null
                val remaining = readTimeoutMs - (elapsedRealtimeMs() - lastReceivedElapsedMs)
                if (remaining > 0L) {
                    runCatching { socket.soTimeout = remaining.coerceAtMost(Int.MAX_VALUE.toLong()).toInt() }
                    continue
                }
                close()
                throw timeout
            } catch (error: IOException) {
                if (closed.get()) return@withContext null
                close()
                throw error
            }
        }
        null
    }

    private fun readExact(buffer: ByteArray) {
        var offset = 0
        while (offset < buffer.size) {
            try {
                val read = input.read(buffer, offset, buffer.size - offset)
                if (read < 0) throw EOFException("Direct peer closed mid-frame")
                offset += read
                lastReceivedElapsedMs = elapsedRealtimeMs()
            } catch (timeout: SocketTimeoutException) {
                if (closed.get()) throw EOFException("Direct connection closed")
                val remaining = readTimeoutMs - (elapsedRealtimeMs() - lastReceivedElapsedMs)
                if (remaining > 0L) {
                    runCatching { socket.soTimeout = remaining.coerceAtMost(Int.MAX_VALUE.toLong()).toInt() }
                    continue
                }
                throw timeout
            }
        }
    }

    override suspend fun sendFrame(frame: ByteArray, priority: Boolean) {
        if (frame.isEmpty() || frame.size > MAX_ENVELOPE_BYTES) {
            throw IOException("Invalid direct frame size: ${frame.size}")
        }
        val done = CompletableDeferred<Unit>()
        synchronized(queueLock) {
            if (closed.get()) throw IOException("Direct connection closed")
            val item = PendingWrite(frame, done)
            if (priority) high.addLast(item) else bulk.addLast(item)
        }
        wakeWriter.trySend(Unit)
        done.await()
    }

    private suspend fun writeLoop() {
        try {
            while (!closed.get()) {
                val next = synchronized(queueLock) {
                    (high.removeFirstOrNull() ?: bulk.removeFirstOrNull()).also { inFlight = it }
                }
                if (next != null) {
                    try {
                        writeFramed(next.frame)
                        next.done.complete(Unit)
                    } catch (error: Exception) {
                        next.done.completeExceptionally(error)
                        throw error
                    } finally {
                        synchronized(queueLock) { if (inFlight === next) inFlight = null }
                    }
                    continue
                }
                val remaining = keepaliveMs - (elapsedRealtimeMs() - lastWriteElapsedMs)
                if (remaining <= 0L) {
                    writeFramed(EMPTY_FRAME)
                    continue
                }
                val woke = withTimeoutOrNull(remaining) { wakeWriter.receive() }
                if (woke == null && !closed.get()) {
                    // Re-check after wakeup in case a frame was queued concurrently.
                    val queued = synchronized(queueLock) { high.isNotEmpty() || bulk.isNotEmpty() }
                    if (!queued && elapsedRealtimeMs() - lastWriteElapsedMs >= keepaliveMs) {
                        writeFramed(EMPTY_FRAME)
                    }
                }
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            close()
        }
    }

    private fun writeFramed(bytes: ByteArray) {
        acquireWakeLock().use {
            output.writeInt(bytes.size)
            if (bytes.isNotEmpty()) output.write(bytes)
            output.flush()
            lastWriteElapsedMs = elapsedRealtimeMs()
        }
    }

    override fun close() {
        if (!closed.compareAndSet(false, true)) return
        runCatching { socket.close() }
        wakeWriter.close()
        scope.cancel()
        val error = IOException("Direct connection closed")
        val pending = synchronized(queueLock) {
            buildList {
                inFlight?.let(::add)
                inFlight = null
                addAll(high)
                addAll(bulk)
                high.clear()
                bulk.clear()
            }
        }
        pending.forEach { it.done.completeExceptionally(error) }
    }

    companion object {
        private val EMPTY_FRAME = ByteArray(0)
    }
}

class RealDirectDialer(
    private val connectTimeoutMs: Long = DIRECT_CONNECT_TIMEOUT_MS,
    private val elapsedRealtimeMs: () -> Long = { System.nanoTime() / 1_000_000L },
    private val acquireWakeLock: () -> AutoCloseable? = { null },
    private val canDial: suspend () -> Unit = {},
) : DirectDialer {
    override suspend fun dial(targets: List<DirectDialTarget>, allowLoopback: Boolean): DirectDialResult? {
        val valid = targets.filter { isValidDirectTarget(it, allowLoopback) }.distinct()
        return raceConnect(valid)
    }

    override suspend fun dialOffer(offer: DirectOffer, allowLoopback: Boolean): DirectDialResult? {
        if (offer.port !in 1..65535 || offer.id.isBlank() || offer.secret.isBlank()) return null
        val key = try {
            decodeBase64Url(offer.secret)
        } catch (_: IllegalArgumentException) {
            return null
        }
        if (key.size != KEY_BYTES) return null
        val aad = offer.id.encodeToByteArray()
        val clientProof = aeadSeal(key, ByteArray(NONCE_BYTES) { 0 }, aad, ByteArray(0))
        val serverNonce = ByteArray(NONCE_BYTES) { 1 }
        val valid = offer.hosts
            .map { it.trim() }
            .filter { it.isNotEmpty() && isAllowedDirectHost(it, allowLoopback) }
            .distinct()
            .map { DirectDialTarget.Host(it, offer.port) }
        return raceConnect(valid) { socket ->
            socket.soTimeout = connectTimeoutMs.toInt()
            val out = socket.getOutputStream()
            out.write(clientProof)
            out.flush()
            val serverTag = ByteArray(TAG_BYTES)
            DataInputStream(socket.getInputStream()).readFully(serverTag)
            aeadOpen(key, serverNonce, aad, serverTag)
        }
    }

    private suspend fun raceConnect(
        valid: List<DirectDialTarget>,
        handshake: ((Socket) -> Unit)? = null,
    ): DirectDialResult? {
        if (valid.isEmpty()) return null
        canDial()
        // Use a detached scope so returning the winning socket never blocks behind slow/unreachable
        // sibling connect() calls (e.g. an unreachable IPv6 ULA or virtual tunnel interface), which
        // would otherwise exceed the peer's 2-second first-frame deadline before hello/pair.request goes out.
        val dialScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        val winner = CompletableDeferred<DirectDialResult?>()
        val claimed = AtomicBoolean(false)
        val winnerRef = AtomicReference<DirectDialResult?>(null)
        val remaining = AtomicInteger(valid.size)
        val sockets = Array(valid.size) { Socket(Proxy.NO_PROXY) }

        fun closeLosers(keepIndex: Int) {
            for (i in sockets.indices) {
                if (i != keepIndex) runCatching { sockets[i].close() }
            }
            dialScope.cancel()
        }

        valid.forEachIndexed { index, target ->
            val socket = sockets[index]
            dialScope.launch {
                try {
                    socket.tcpNoDelay = true
                    socket.keepAlive = true
                    val host = target.host.removePrefix("[").removeSuffix("]")
                    socket.connect(InetSocketAddress(host, target.port), connectTimeoutMs.toInt())
                    handshake?.invoke(socket)
                    if (claimed.compareAndSet(false, true)) {
                        val conn = RealDirectConnection(
                            socket = socket,
                            target = target,
                            elapsedRealtimeMs = elapsedRealtimeMs,
                            acquireWakeLock = acquireWakeLock,
                        )
                        val result = DirectDialResult(conn, target)
                        winnerRef.set(result)
                        winner.complete(result)
                        closeLosers(index)
                    } else {
                        runCatching { socket.close() }
                    }
                } catch (_: Exception) {
                    runCatching { socket.close() }
                    if (remaining.decrementAndGet() == 0 && claimed.compareAndSet(false, true)) {
                        winner.complete(null)
                        dialScope.cancel()
                    }
                }
            }
        }

        return try {
            winner.await()
        } catch (cancelled: CancellationException) {
            if (claimed.compareAndSet(false, true)) {
                closeLosers(-1)
            } else {
                winnerRef.getAndSet(null)?.connection?.close()
                closeLosers(-1)
            }
            throw cancelled
        }
    }
}
