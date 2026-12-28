package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.*
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import java.io.IOException
import kotlin.math.ceil

private const val PAGE_READY_TIMEOUT_MS = 10_000L
private const val BROKER_PUBLISH_RATE_PER_SEC = 6.0
private const val BROKER_PUBLISH_BURST = 10.0

internal class PageSession(
    val id: String,
    val broker: Boolean,
    val output: Channel<LocalPreviewChannel.Event>,
) {
    var ready: Boolean = false
    var received: ULong = 0uL
    var sent: ULong = 0uL
    var bytes: Long = 0L
    var readyTimer: Job? = null
}

internal class BrokerRateBucket(private val nowMs: () -> Long) {
    private var tokens = BROKER_PUBLISH_BURST
    private var lastMs = nowMs()

    fun takeDelayMs(): Long {
        val now = nowMs()
        val elapsedSec = ((now - lastMs).coerceAtLeast(0L)) / 1000.0
        lastMs = now
        tokens = minOf(BROKER_PUBLISH_BURST, tokens + elapsedSec * BROKER_PUBLISH_RATE_PER_SEC)
        return if (tokens >= 1.0) {
            tokens -= 1.0
            0L
        } else {
            val deficit = 1.0 - tokens
            tokens = 0.0
            ceil((deficit / BROKER_PUBLISH_RATE_PER_SEC) * 1000.0).toLong().coerceAtLeast(1L)
        }
    }
}

internal suspend fun PhoneEngine.openLocalPreviewImpl(macId: String, broker: Boolean): LocalPreviewChannel {
    val directMac = command {
        if (isDirectMac(macId)) {
            if (broker) throw LocalPreviewException.Unsupported()
            connectDirectPeer(macId, resetBackoff = true)
            true
        } else {
            false
        }
    }

    if (!broker) {
        val directReady = if (directMac) {
            ensureDirectPeerReady(macId)
        } else {
            ensureDirectAccel(macId, explicit = true)
        }
        if (!directReady) throw LocalPreviewException.NoDirectPath()
    }

    return command {
        val mac = current.macs[macId]
        if (mac == null || !mac.online || !mac.fullSynced) throw IOException(COMPUTER_OFFLINE)
        if (!mac.caps.localTransfer || !mac.caps.binary || !capabilities.binary) {
            throw LocalPreviewException.Unsupported()
        }
        if (!broker && !hasActiveDirectLink(macId)) {
            throw LocalPreviewException.NoDirectPath()
        }
        finishPage(macId)
        val id = randomDeviceId()
        val output = Channel<LocalPreviewChannel.Event>(capacity = 64)
        val page = PageSession(id = id, broker = broker, output = output)
        pages[macId] = page
        page.readyTimer = scope.launch {
            delay(PAGE_READY_TIMEOUT_MS)
            post { stopPage(macId, id) }
        }
        val sent = if (broker) {
            sendOverMqtt(macId, PreviewStart(id = id, broker = true), priority = true)
        } else {
            send(macId, PreviewStart(id = id, broker = false))
        }
        if (sent == null) {
            finishPage(macId, id)
            throw IOException(COMPUTER_OFFLINE)
        }
        LocalPreviewChannel(
            events = output,
            send = { data -> sendPageData(macId, id, data) },
            close = { post { stopPage(macId, id) } },
        )
    }
}

private fun PhoneEngine.hasActiveDirectLink(macId: String): Boolean =
    if (isDirectMac(macId)) directPeers[macId]?.connection != null else directAccel[macId]?.connection != null

internal fun PhoneEngine.readyPage(macId: String, id: String) {
    val page = pages[macId] ?: return
    if (page.id != id || page.ready) return
    page.readyTimer?.cancel()
    page.readyTimer = null
    page.ready = true
    page.output.trySend(LocalPreviewChannel.Event.Ready)
}

internal fun PhoneEngine.finishPage(macId: String, id: String? = null) {
    val page = pages[macId] ?: return
    if (id != null && page.id != id) return
    page.readyTimer?.cancel()
    page.readyTimer = null
    pages.remove(macId)
    page.output.close()
}

internal fun PhoneEngine.finishAllPages() {
    for (id in pages.keys.toList()) finishPage(id)
}

internal suspend fun PhoneEngine.stopPage(macId: String, id: String) {
    val page = pages[macId] ?: return
    if (page.id != id) return
    finishPage(macId, id)
    if (page.broker) {
        sendOverMqtt(macId, PreviewEnd(id = id), priority = true)
    } else {
        send(macId, PreviewEnd(id = id))
    }
}

private fun PhoneEngine.recordPageBrokerUsage(macId: String, id: String, frameBytes: Int) {
    val page = pages[macId] ?: return
    if (page.id != id || !page.broker) return
    // The sender publishes once and the broker delivers once; estimate billable round-trip traffic.
    page.bytes += frameBytes.toLong() * 2L
    page.output.trySend(LocalPreviewChannel.Event.Usage(page.bytes))
}

internal suspend fun PhoneEngine.receivePage(
    macId: String,
    head: PreviewData,
    data: ByteArray?,
    fromBroker: Boolean,
    wireBytes: Int,
) {
    val page = pages[macId] ?: return
    if (page.id != head.id) return
    if (page.broker != fromBroker || !page.ready || data == null) {
        stopPage(macId, page.id)
        return
    }
    if (head.seq < page.received) return
    if (head.seq != page.received || !page.output.trySend(LocalPreviewChannel.Event.Data(data)).isSuccess) {
        stopPage(macId, page.id)
        return
    }
    page.received += 1uL
    recordPageBrokerUsage(macId, page.id, wireBytes)
}

private suspend fun PhoneEngine.sendPageData(macId: String, id: String, data: ByteArray): Boolean {
    if (data.size > ASSET_CHUNK_BYTES) return false
    val prepared = command {
        val page = pages[macId] ?: return@command null
        if (page.id != id || !page.ready) return@command null
        val mac = current.macs[macId] ?: return@command null
        if (!mac.online || !mac.fullSynced || !mac.caps.binary || !capabilities.binary) return@command null
        val keys = vault.pairing(macId) ?: return@command null
        val user = topicUser(macId) ?: return@command null
        val topic = topicUp(user, macId)
        val seq = page.sent
        page.sent += 1uL
        val head = WireCodec.blobHeader(PreviewData(id = id, seq = seq), nowMs())
        val frame = sealBlob(keys.p2m, topic, vault.phoneId, keys.kid, head, data)
        if (!page.broker) {
            val conn = if (keys.isDirect) directPeers[macId]?.connection else directAccel[macId]?.connection
            if (conn == null) return@command null
            PreparedPageSend.Direct(conn, frame, isDirectPeer = keys.isDirect)
        } else {
            val delayMs = previewBrokerBucket.takeDelayMs()
            PreparedPageSend.Broker(topic, frame, delayMs)
        }
    } ?: return false

    return when (prepared) {
        is PreparedPageSend.Direct -> {
            try {
                prepared.conn.sendFrame(prepared.frame, priority = false)
                true
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                post {
                    if (prepared.isDirectPeer) {
                        onDirectPeerLost(macId, prepared.conn, "Direct preview send failed")
                    } else {
                        onBrokerDirectAccelLost(macId, prepared.conn)
                    }
                }
                false
            }
        }
        is PreparedPageSend.Broker -> {
            if (prepared.delayMs > 0L) delay(prepared.delayMs)
            command {
                val page = pages[macId] ?: return@command false
                if (page.id != id || !page.broker || brokerConnection !is ConnectionState.Connected) {
                    return@command false
                }
                val published = mqtt?.publish(prepared.topic, prepared.frame, priority = false) != null
                if (published) recordPageBrokerUsage(macId, id, prepared.frame.size)
                published
            }
        }
    }
}

private sealed interface PreparedPageSend {
    class Direct(
        val conn: com.naituw.humaninloop.transport.DirectConnection,
        val frame: ByteArray,
        val isDirectPeer: Boolean,
    ) : PreparedPageSend

    class Broker(
        val topic: String,
        val frame: ByteArray,
        val delayMs: Long,
    ) : PreparedPageSend
}
