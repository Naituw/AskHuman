package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.ASSET_CHUNK_BYTES
import com.naituw.humaninloop.protocol.randomDeviceId
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.net.URI
import java.util.Base64
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

private const val MAX_PROXY_STREAMS = 64
private const val MAX_PROXY_HEADER_BYTES = 16 * 1024
private const val PROXY_READ_BUFFER_BYTES = 32 * 1024

/**
 * Private loopback HTTP / CONNECT proxy for a single Local Preview session.
 *
 * Supports both:
 *  - `CONNECT mac.localhost:<port> HTTP/1.1` (HTTPS, WebSockets, CONNECT tunnels), and
 *  - Plain HTTP proxy requests `METHOD http://mac.localhost:<port>/path HTTP/1.1`
 *    (how Android WebView routes `http://` traffic through an HTTP proxy).
 *
 * Every request requires `Proxy-Authorization: Basic <AskHuman:password>` and explicit
 * per-port authorization so no other app or unauthorized port can use the tunnel.
 */
class LocalWebProxy(
    private val channel: LocalPreviewChannel,
    private val authorize: suspend (Int) -> Boolean,
    dispatcher: CoroutineDispatcher = Dispatchers.IO,
) {
    val password: String = randomDeviceId()

    private val expectedAuthHeader: String =
        "Basic " + Base64.getEncoder().encodeToString("AskHuman:$password".encodeToByteArray())

    private val scope = CoroutineScope(SupervisorJob() + dispatcher)
    private val server = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
    private val nextStreamId = AtomicInteger(1)
    private val streams = ConcurrentHashMap<UInt, Socket>()
    private val stopped = AtomicBoolean(false)

    private class PendingWrite(
        val encoded: ByteArray,
        val done: CompletableDeferred<Boolean>,
    )

    private val writeQueue = Channel<PendingWrite>(Channel.UNLIMITED)

    val port: Int get() = server.localPort

    fun start(): Int {
        scope.launch { drainWrites() }
        scope.launch { acceptLoop() }
        return port
    }

    fun stop() {
        if (!stopped.compareAndSet(false, true)) return
        runCatching { server.close() }
        for (socket in streams.values) {
            runCatching { socket.close() }
        }
        streams.clear()
        writeQueue.close()
        scope.launch { runCatching { channel.close() } }
        scope.cancel()
    }

    suspend fun receive(batch: ByteArray) {
        val records = PreviewRecord.decode(batch)
        withContext(Dispatchers.IO) {
            for (part in records) {
                require(part.port == 0) { "Unexpected non-zero port from Mac preview stream" }
                val socket = streams[part.stream] ?: continue
                if (part.data.isEmpty()) {
                    streams.remove(part.stream, socket)
                    runCatching { socket.close() }
                } else {
                    val ok = try {
                        val out = socket.getOutputStream()
                        out.write(part.data)
                        out.flush()
                        true
                    } catch (_: Exception) {
                        false
                    }
                    if (!ok) {
                        streams.remove(part.stream, socket)
                        runCatching { socket.close() }
                    }
                }
            }
        }
    }

    private suspend fun acceptLoop() {
        try {
            while (!stopped.get()) {
                val socket = server.accept()
                if (stopped.get() || streams.size >= MAX_PROXY_STREAMS) {
                    runCatching { socket.close() }
                    continue
                }
                runCatching { socket.tcpNoDelay = true }
                val id = nextStreamId.getAndIncrement().toUInt()
                streams[id] = socket
                scope.launch { serve(socket, id) }
            }
        } catch (_: Exception) {
            // Expected when stopped closes the listening socket.
        }
    }

    private suspend fun serve(socket: Socket, id: UInt) {
        var openedOnMac = false
        try {
            val input = socket.getInputStream()
            val (headerBytes, trailing) = readHeaderBlock(input) ?: return
            val headerText = headerBytes.toString(Charsets.ISO_8859_1)
            val lines = headerText.split("\r\n")
            if (lines.isEmpty()) return

            val authorizedHeader = lines.drop(1).any { line ->
                val colon = line.indexOf(':')
                colon > 0 &&
                    line.substring(0, colon).trim().equals("proxy-authorization", ignoreCase = true) &&
                    line.substring(colon + 1).trim() == expectedAuthHeader
            }
            if (!authorizedHeader) {
                refuse(
                    socket,
                    "407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"AskHuman\"",
                )
                return
            }

            val fields = lines[0].split(' ')
            if (fields.size != 3) {
                refuse(socket, "400 Bad Request")
                return
            }
            val method = fields[0]
            val target = fields[1]
            val version = fields[2]

            if (method.equals("CONNECT", ignoreCase = true)) {
                val expectedPrefix = "${LocalPreviewTarget.PROXY_HOST}:"
                if (!target.startsWith(expectedPrefix, ignoreCase = true)) {
                    refuse(socket, "403 Forbidden")
                    return
                }
                val targetPort = target.substring(expectedPrefix.length).toIntOrNull()
                if (targetPort == null || targetPort !in 1..65535 || !authorize(targetPort) || stopped.get()) {
                    refuse(socket, "403 Forbidden")
                    return
                }
                writeRaw(socket, "HTTP/1.1 200 Connection Established\r\n\r\n".encodeToByteArray())
                if (!enqueue(PreviewRecord(id, targetPort, trailing))) return
                openedOnMac = true
            } else {
                val parsed = parseHttpProxyTarget(target)
                if (parsed == null || !authorize(parsed.port) || stopped.get()) {
                    refuse(socket, "403 Forbidden")
                    return
                }
                val rewritten = rewriteHttpRequest(method, parsed.originPath, version, lines.drop(1), parsed.port)
                val initial = ByteArray(rewritten.size + trailing.size)
                rewritten.copyInto(initial, 0)
                trailing.copyInto(initial, rewritten.size)
                if (!enqueue(PreviewRecord(id, parsed.port, initial))) return
                openedOnMac = true
            }

            val buf = ByteArray(PROXY_READ_BUFFER_BYTES)
            while (!stopped.get()) {
                val n = input.read(buf)
                if (n <= 0) break
                if (!enqueue(PreviewRecord(id, 0, buf.copyOf(n)))) return
            }
        } catch (_: Exception) {
            // Stream closed or reset.
        } finally {
            streams.remove(id, socket)
            runCatching { socket.close() }
            if (openedOnMac && !stopped.get()) {
                enqueue(PreviewRecord(id, 0, ByteArray(0)))
            }
        }
    }

    private data class HttpProxyTarget(val port: Int, val originPath: String)

    private fun parseHttpProxyTarget(target: String): HttpProxyTarget? {
        val uri = try { URI(target) } catch (_: Exception) { return null }
        if (!uri.scheme.equals("http", ignoreCase = true)) return null
        if (uri.rawUserInfo != null) return null
        if (!uri.host.equals(LocalPreviewTarget.PROXY_HOST, ignoreCase = true)) return null
        val port = if (uri.port != -1) uri.port else 80
        if (port !in 1..65535) return null
        val path = uri.rawPath.orEmpty().ifEmpty { "/" }
        val query = uri.rawQuery?.let { "?$it" }.orEmpty()
        return HttpProxyTarget(port = port, originPath = "$path$query")
    }

    private fun rewriteHttpRequest(
        method: String,
        originPath: String,
        version: String,
        headerLines: List<String>,
        targetPort: Int,
    ): ByteArray {
        val isUpgrade = headerLines.any { line ->
            val colon = line.indexOf(':')
            colon > 0 && line.substring(0, colon).trim().equals("upgrade", ignoreCase = true)
        }
        val sb = StringBuilder()
        sb.append(method).append(' ').append(originPath).append(' ').append(version).append("\r\n")
        var sawHost = false
        for (line in headerLines) {
            val colon = line.indexOf(':')
            if (colon <= 0) continue
            val name = line.substring(0, colon).trim()
            val value = line.substring(colon + 1).trim()
            when {
                name.equals("proxy-authorization", ignoreCase = true) -> continue
                name.equals("proxy-connection", ignoreCase = true) -> continue
                name.equals("connection", ignoreCase = true) && !isUpgrade -> continue
                name.equals("host", ignoreCase = true) -> {
                    sawHost = true
                    sb.append("Host: localhost:").append(targetPort).append("\r\n")
                }
                else -> sb.append(name).append(": ").append(value).append("\r\n")
            }
        }
        if (!sawHost) {
            sb.append("Host: localhost:").append(targetPort).append("\r\n")
        }
        if (!isUpgrade) {
            // Prevent connection reuse across plain-HTTP proxy requests so Proxy-Authorization
            // is always stripped and never forwarded to an upstream origin server.
            sb.append("Connection: close\r\n")
        }
        sb.append("\r\n")
        return sb.toString().toByteArray(Charsets.ISO_8859_1)
    }

    private fun readHeaderBlock(input: InputStream): Pair<ByteArray, ByteArray>? {
        val acc = ByteArrayOutputStream()
        val buf = ByteArray(4096)
        while (acc.size() < MAX_PROXY_HEADER_BYTES) {
            val n = input.read(buf, 0, minOf(buf.size, MAX_PROXY_HEADER_BYTES - acc.size()))
            if (n <= 0) return null
            acc.write(buf, 0, n)
            val bytes = acc.toByteArray()
            val end = indexOfHeaderEnd(bytes)
            if (end >= 0) {
                val head = bytes.copyOfRange(0, end)
                val trailing = bytes.copyOfRange(end + 4, bytes.size)
                return head to trailing
            }
        }
        return null
    }

    private fun indexOfHeaderEnd(bytes: ByteArray): Int {
        for (i in 0..bytes.size - 4) {
            if (bytes[i] == '\r'.code.toByte() &&
                bytes[i + 1] == '\n'.code.toByte() &&
                bytes[i + 2] == '\r'.code.toByte() &&
                bytes[i + 3] == '\n'.code.toByte()
            ) {
                return i
            }
        }
        return -1
    }

    private fun refuse(socket: Socket, statusAndHeaders: String) {
        val response = "HTTP/1.1 $statusAndHeaders\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        runCatching { writeRaw(socket, response.encodeToByteArray()) }
    }

    private fun writeRaw(socket: Socket, bytes: ByteArray) {
        val out = socket.getOutputStream()
        out.write(bytes)
        out.flush()
    }

    private suspend fun enqueue(record: PreviewRecord): Boolean {
        if (stopped.get()) return false
        val encoded = record.encode()
        if (encoded.size > ASSET_CHUNK_BYTES) {
            // Split oversized records while keeping port on the first chunk only.
            val maxPayload = ASSET_CHUNK_BYTES - PreviewRecord.HEADER_BYTES
            var offset = 0
            var first = true
            while (offset < record.data.size) {
                val end = minOf(offset + maxPayload, record.data.size)
                val part = PreviewRecord(
                    stream = record.stream,
                    port = if (first) record.port else 0,
                    data = record.data.copyOfRange(offset, end),
                )
                first = false
                if (!enqueueSingle(part.encode())) return false
                offset = end
            }
            return true
        }
        return enqueueSingle(encoded)
    }

    private suspend fun enqueueSingle(encoded: ByteArray): Boolean {
        val done = CompletableDeferred<Boolean>()
        if (!writeQueue.trySend(PendingWrite(encoded, done)).isSuccess) return false
        return try {
            done.await()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            false
        }
    }

    // Coalesce queued records up to ASSET_CHUNK_BYTES without introducing artificial timer delay.
    private suspend fun drainWrites() {
        var carry: PendingWrite? = null
        try {
            while (!stopped.get()) {
                val first = carry ?: writeQueue.receiveCatching().getOrNull() ?: break
                carry = null
                val batch = ByteArrayOutputStream(first.encoded.size)
                val writers = mutableListOf(first.done)
                batch.write(first.encoded)
                while (true) {
                    val next = writeQueue.tryReceive().getOrNull() ?: break
                    if (batch.size() + next.encoded.size > ASSET_CHUNK_BYTES) {
                        carry = next
                        break
                    }
                    batch.write(next.encoded)
                    writers.add(next.done)
                }
                val ok = if (stopped.get()) false else channel.send(batch.toByteArray())
                for (w in writers) w.complete(ok)
                if (!ok) {
                    stop()
                    break
                }
            }
        } finally {
            carry?.done?.complete(false)
            while (true) {
                val leftover = writeQueue.tryReceive().getOrNull() ?: break
                leftover.done.complete(false)
            }
        }
    }
}
