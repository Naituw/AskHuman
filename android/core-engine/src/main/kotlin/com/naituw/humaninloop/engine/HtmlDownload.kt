package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.AssetKey
import com.naituw.humaninloop.store.LocalStore
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer

private const val HTML_BLOCK_ENTRY_BYTES = 36
private const val HTML_BLOCK_MIN_BYTES = 4096
private const val HTML_BLOCK_MAX_BYTES = 65536

internal data class HtmlBlock(
    val start: Int,
    val end: Int,
    val hashHex: String,
) {
    val size: Int get() = end - start
}

/**
 * Parses the Mac's wire block map (`[length:u32 BE, sha256:32]` repeated) into contiguous byte ranges.
 * Matches Rust `web_html` and iOS `HtmlBlock.parse`.
 */
internal fun parseHtmlBlockMap(map: ByteArray): List<HtmlBlock> {
    require(map.isNotEmpty() && map.size % HTML_BLOCK_ENTRY_BYTES == 0) { "Malformed HTML block map" }
    val count = map.size / HTML_BLOCK_ENTRY_BYTES
    val result = ArrayList<HtmlBlock>(count)
    val buf = ByteBuffer.wrap(map)
    var offset = 0
    for (i in 0 until count) {
        val pos = i * HTML_BLOCK_ENTRY_BYTES
        val size = buf.getInt(pos)
        val isLast = i == count - 1
        require(size in 1..HTML_BLOCK_MAX_BYTES) { "Invalid HTML block size" }
        require(size >= HTML_BLOCK_MIN_BYTES || isLast) { "Undersized non-final HTML block" }
        require(offset.toLong() + size.toLong() <= MAX_ASSET_BYTES.toLong()) { "HTML block map exceeds asset limit" }
        val hash = map.copyOfRange(pos + 4, pos + HTML_BLOCK_ENTRY_BYTES).toHexStringLower()
        result.add(HtmlBlock(offset, offset + size, hash))
        offset += size
    }
    return result
}

private fun ByteArray.toHexStringLower(): String {
    val chars = CharArray(size * 2)
    val digits = "0123456789abcdef"
    for (i in indices) {
        val v = this[i].toInt() and 0xff
        chars[i * 2] = digits[v ushr 4]
        chars[i * 2 + 1] = digits[v and 0x0f]
    }
    return String(chars)
}

/**
 * Reconstructs a large HTML asset over Broker mode by reusing verified content-defined blocks from
 * recently cached HTML files for the same Mac, downloading only missing ranges (DEFLATE-compressed).
 */
internal class HtmlDownload {
    var ticket: String = ""
        private set
    var map: ByteArray = ByteArray(0)
        private set
    var digest: String? = null
        private set

    private var blocks: List<HtmlBlock> = emptyList()
    private val pieces = mutableMapOf<String, ByteArray>()
    private val pending = mutableListOf<HtmlBlock>()
    private val parts = mutableMapOf<ULong, ByteArray>()
    private var first: HtmlChunk? = null

    sealed interface Step {
        data object Waiting : Step
        data class More(val progress: Double) : Step
        data class Complete(val bytes: ByteArray) : Step
    }

    fun nextRequest(assetId: String): HtmlGet {
        ticket = randomDeviceId()
        first = null
        parts.clear()
        pending.clear()
        val ranges = mutableListOf<HtmlRange>()
        val seen = mutableSetOf<String>()
        var bytes = 0
        val maxWindow = MAX_ASSET_CHUNKS_PER_GET * ASSET_CHUNK_BYTES
        for (block in blocks) {
            if (block.hashHex in pieces || !seen.add(block.hashHex)) continue
            val size = block.size
            if (bytes + size > maxWindow) break
            val last = ranges.lastOrNull()
            if (last != null && last.start + last.size == block.start) {
                ranges[ranges.lastIndex] = last.copy(size = last.size + size)
            } else {
                ranges.add(HtmlRange(start = block.start, size = size))
            }
            bytes += size
            pending.add(block)
        }
        return HtmlGet(assetId = assetId, ticket = ticket, ranges = ranges)
    }

    fun receive(chunk: HtmlChunk, data: ByteArray, macId: String, store: LocalStore): Step {
        if (blocks.isEmpty()) {
            val hash = chunk.sha256
            require(
                chunk.total == 1uL && chunk.index == 0uL && !chunk.deflated &&
                    hash != null && hash.length == 64,
            ) { "Malformed HTML manifest chunk" }
            blocks = parseHtmlBlockMap(data)
            map = data.copyOf()
            digest = hash.lowercase()
            reuseCachedBlocks(macId, store)
        } else {
            require(chunk.total <= MAX_ASSET_CHUNKS_PER_GET.toULong() && chunk.index < chunk.total) {
                "Malformed HTML range chunk"
            }
            val head = first
            if (head != null) {
                require(head.total == chunk.total && head.deflated == chunk.deflated) {
                    "Inconsistent HTML chunk window"
                }
            } else {
                first = chunk
            }
            parts[chunk.index] = data
            if (parts.size != chunk.total.toInt()) return Step.Waiting

            val packet = ByteArrayOutputStream()
            for (i in 0uL until chunk.total) {
                packet.write(requireNotNull(parts[i]) { "Missing HTML chunk index $i" })
            }
            val expectedSize = pending.sumOf { it.size }
            val raw = if (chunk.deflated) {
                rawInflate(packet.toByteArray(), maxBytes = expectedSize)
            } else {
                packet.toByteArray()
            }
            require(raw.size == expectedSize) { "HTML range payload size mismatch" }
            var cursor = 0
            for (block in pending) {
                val part = raw.copyOfRange(cursor, cursor + block.size)
                require(sha256Hex(part) == block.hashHex) { "HTML block checksum mismatch" }
                pieces[block.hashHex] = part
                cursor += block.size
            }
        }

        val totalSize = blocks.last().end
        val received = blocks.sumOf { if (it.hashHex in pieces) it.size else 0 }
        if (received < totalSize) {
            return Step.More(received.toDouble() / totalSize.toDouble())
        }
        val file = ByteArray(totalSize)
        var pos = 0
        for (block in blocks) {
            val part = requireNotNull(pieces[block.hashHex]) { "Missing HTML block piece" }
            part.copyInto(file, pos)
            pos += part.size
        }
        return Step.Complete(file)
    }

    private fun reuseCachedBlocks(macId: String, store: LocalStore) {
        val missing = blocks.mapTo(mutableSetOf()) { it.hashHex }
        for ((prevAssetId, prevMapBytes) in store.htmlBlockMaps(macId)) {
            if (missing.isEmpty()) break
            if (!isValidId(prevAssetId)) continue
            val previous = try {
                parseHtmlBlockMap(prevMapBytes)
            } catch (_: IllegalArgumentException) {
                continue
            }
            if (previous.none { it.hashHex in missing }) continue
            val cachedBytes = store.asset(AssetKey(macId, prevAssetId, null)) ?: continue
            if (cachedBytes.size != previous.last().end) continue
            for (block in previous) {
                if (block.hashHex !in missing) continue
                val slice = cachedBytes.copyOfRange(block.start, block.end)
                if (sha256Hex(slice) == block.hashHex) {
                    pieces[block.hashHex] = slice
                    missing.remove(block.hashHex)
                }
            }
        }
    }
}
