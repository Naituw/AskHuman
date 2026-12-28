package com.naituw.humaninloop.engine

import kotlinx.coroutines.channels.ReceiveChannel
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.net.URI
import java.nio.ByteBuffer

sealed class LocalPreviewException(message: String) : IOException(message) {
    class NoDirectPath : LocalPreviewException("No direct connection")
    class Unsupported : LocalPreviewException("Local preview is unsupported by the origin device")
}

class LocalPreviewChannel(
    val events: ReceiveChannel<Event>,
    val send: suspend (ByteArray) -> Boolean,
    val close: suspend () -> Unit,
) {
    sealed interface Event {
        data object Ready : Event
        class Data(val bytes: ByteArray) : Event
        data class Usage(val bytes: Long) : Event
    }
}

/**
 * Canonicalized localhost target routed through AskHuman's private `mac.localhost` proxy so
 * loopback traffic never reaches the phone's own loopback interface.
 */
data class LocalPreviewTarget(
    val url: String,
    val scheme: String,
    val port: Int,
) {
    companion object {
        const val PROXY_HOST = "mac.localhost"

        fun isLoopback(rawUrl: String): Boolean {
            val uri = try { URI(rawUrl) } catch (_: Exception) { return false }
            val host = uri.host?.lowercase() ?: return false
            return host == "localhost" || host == PROXY_HOST || host == "127.0.0.1" || host == "[::1]" || host == "::1"
        }

        fun parse(rawUrl: String): LocalPreviewTarget? {
            if (!isLoopback(rawUrl)) return null
            val uri = try { URI(rawUrl) } catch (_: Exception) { return null }
            val scheme = uri.scheme?.lowercase() ?: return null
            if (scheme != "http" && scheme != "https") return null
            if (uri.rawUserInfo != null) return null
            val port = if (uri.port != -1) uri.port else if (scheme == "https") 443 else 80
            if (port !in 1..65535) return null
            val path = uri.rawPath.orEmpty().ifEmpty { "/" }
            val query = uri.rawQuery?.let { "?$it" }.orEmpty()
            val fragment = uri.rawFragment?.let { "#$it" }.orEmpty()
            val canonical = "$scheme://$PROXY_HOST:$port$path$query$fragment"
            return LocalPreviewTarget(url = canonical, scheme = scheme, port = port)
        }
    }
}

/**
 * Framed preview stream record matching Rust `web_preview.rs` and iOS `PreviewRecord`:
 * `[stream:u32 BE][port:u16 BE][size:u32 BE][data]`.
 * A nonzero port opens the stream; port zero with empty data closes it.
 */
class PreviewRecord(
    val stream: UInt,
    val port: Int,
    val data: ByteArray,
) {
    fun encode(): ByteArray {
        require(stream > 0u && port in 0..65535) { "Invalid preview record header" }
        val buf = ByteBuffer.allocate(HEADER_BYTES + data.size)
            .putInt(stream.toInt())
            .putShort(port.toShort())
            .putInt(data.size)
            .put(data)
        return buf.array()
    }

    companion object {
        const val HEADER_BYTES = 10

        fun decode(batch: ByteArray): List<PreviewRecord> {
            val parts = mutableListOf<PreviewRecord>()
            val buf = ByteBuffer.wrap(batch)
            var offset = 0
            while (offset < batch.size) {
                require(batch.size - offset >= HEADER_BYTES) { "Truncated preview record header" }
                val stream = buf.getInt(offset).toUInt()
                val port = buf.getShort(offset + 4).toInt() and 0xffff
                val size = buf.getInt(offset + 6)
                offset += HEADER_BYTES
                require(stream > 0u && size >= 0 && batch.size - offset >= size) { "Malformed preview record" }
                parts.add(PreviewRecord(stream, port, batch.copyOfRange(offset, offset + size)))
                offset += size
            }
            return parts
        }

        fun encodeBatch(records: List<PreviewRecord>): ByteArray {
            val out = ByteArrayOutputStream()
            for (r in records) out.write(r.encode())
            return out.toByteArray()
        }
    }
}
