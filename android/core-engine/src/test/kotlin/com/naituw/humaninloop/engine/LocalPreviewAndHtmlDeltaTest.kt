package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.*
import com.naituw.humaninloop.transport.*
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.*
import kotlinx.serialization.json.Json
import org.junit.jupiter.api.Assertions.*
import org.junit.jupiter.api.Test
import java.io.ByteArrayOutputStream
import java.net.Socket
import java.nio.ByteBuffer
import java.util.Base64

class LocalPreviewAndHtmlDeltaTest {
    @Test
    fun localPreviewTargetCanonicalizesLoopbackAndRejectsNonLoopbackOrCredentials() {
        val http = LocalPreviewTarget.parse("http://localhost:3000/app?x=1#top")
        assertNotNull(http)
        assertEquals("http://mac.localhost:3000/app?x=1#top", http!!.url)
        assertEquals(3000, http.port)
        assertEquals("http", http.scheme)

        val v4 = LocalPreviewTarget.parse("https://127.0.0.1/secure")
        assertNotNull(v4)
        assertEquals("https://mac.localhost:443/secure", v4!!.url)
        assertEquals(443, v4.port)

        val v6 = LocalPreviewTarget.parse("http://[::1]:5173")
        assertNotNull(v6)
        assertEquals("http://mac.localhost:5173/", v6!!.url)
        assertEquals(5173, v6.port)

        assertNull(LocalPreviewTarget.parse("https://example.com:3000/"))
        assertNull(LocalPreviewTarget.parse("http://user:pass@localhost:3000/"))
        assertNull(LocalPreviewTarget.parse("ws://localhost:3000/"))
        assertNull(LocalPreviewTarget.parse("file:///etc/passwd"))
    }

    @Test
    fun previewRecordRoundTripsAndRejectsTruncatedFrames() {
        val batch = PreviewRecord.encodeBatch(
            listOf(
                PreviewRecord(1u, 3000, "GET / HTTP/1.1\r\n\r\n".encodeToByteArray()),
                PreviewRecord(1u, 0, ByteArray(0)),
            ),
        )
        val decoded = PreviewRecord.decode(batch)
        assertEquals(2, decoded.size)
        assertEquals(1u, decoded[0].stream)
        assertEquals(3000, decoded[0].port)
        assertEquals("GET / HTTP/1.1\r\n\r\n", decoded[0].data.decodeToString())
        assertEquals(1u, decoded[1].stream)
        assertEquals(0, decoded[1].port)
        assertEquals(0, decoded[1].data.size)

        assertThrows(IllegalArgumentException::class.java) {
            PreviewRecord.decode(batch.copyOf(5))
        }
    }

    @Test
    fun localWebProxyHandlesAuthConnectPlainHttpAndPortDenial(): Unit = runBlocking {
        val events = Channel<LocalPreviewChannel.Event>(64)
        val upstreamBatches = Channel<ByteArray>(64)
        val channel = LocalPreviewChannel(
            events = events,
            send = { batch ->
                upstreamBatches.trySend(batch).isSuccess
            },
            close = { events.close() },
        )
        val allowedPorts = setOf(3000)
        val proxy = LocalWebProxy(channel, authorize = { it in allowedPorts })
        val port = proxy.start()
        val authHeader = "Basic " + Base64.getEncoder().encodeToString("AskHuman:${proxy.password}".encodeToByteArray())

        try {
            // 1. Missing Proxy-Authorization -> 407 challenge.
            val unauthResp = withContext(Dispatchers.IO) {
                Socket("127.0.0.1", port).use { s ->
                    s.getOutputStream().write("CONNECT mac.localhost:3000 HTTP/1.1\r\n\r\n".encodeToByteArray())
                    s.getOutputStream().flush()
                    s.getInputStream().readBytes().decodeToString()
                }
            }
            assertTrue(unauthResp.startsWith("HTTP/1.1 407 "), unauthResp)

            // 2. Unauthorized port -> 403 Forbidden.
            val deniedResp = withContext(Dispatchers.IO) {
                Socket("127.0.0.1", port).use { s ->
                    val req = "CONNECT mac.localhost:9999 HTTP/1.1\r\nProxy-Authorization: $authHeader\r\n\r\n"
                    s.getOutputStream().write(req.encodeToByteArray())
                    s.getOutputStream().flush()
                    s.getInputStream().readBytes().decodeToString()
                }
            }
            assertTrue(deniedResp.startsWith("HTTP/1.1 403 "), deniedResp)

            // 3. Plain HTTP proxy request -> rewrites request target & Host, strips Proxy-Authorization, tunnels response.
            val httpClient = async(Dispatchers.IO) {
                Socket("127.0.0.1", port).use { s ->
                    val req = buildString {
                        append("GET http://mac.localhost:3000/api/hello?k=1 HTTP/1.1\r\n")
                        append("Host: mac.localhost:3000\r\n")
                        append("Proxy-Authorization: $authHeader\r\n")
                        append("Proxy-Connection: keep-alive\r\n")
                        append("X-Custom: ok\r\n\r\n")
                    }
                    s.getOutputStream().write(req.encodeToByteArray())
                    s.getOutputStream().flush()
                    s.getInputStream().readBytes().decodeToString()
                }
            }
            val firstBatch = withTimeout(5_000) { upstreamBatches.receive() }
            val openRec = PreviewRecord.decode(firstBatch).first()
            assertEquals(3000, openRec.port)
            val forwarded = openRec.data.decodeToString()
            assertTrue(forwarded.startsWith("GET /api/hello?k=1 HTTP/1.1\r\n"), forwarded)
            assertTrue("Host: localhost:3000\r\n" in forwarded, forwarded)
            assertTrue("Connection: close\r\n" in forwarded, forwarded)
            assertTrue("X-Custom: ok\r\n" in forwarded, forwarded)
            assertFalse(forwarded.contains("Proxy-Authorization", ignoreCase = true), forwarded)

            val httpReply = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nworld".encodeToByteArray()
            proxy.receive(
                PreviewRecord.encodeBatch(
                    listOf(
                        PreviewRecord(openRec.stream, 0, httpReply),
                        PreviewRecord(openRec.stream, 0, ByteArray(0)),
                    ),
                ),
            )
            assertEquals("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nworld", httpClient.await())

            // 4. CONNECT tunnel -> 200 Connection Established + bidirectional payload.
            val connectClient = async(Dispatchers.IO) {
                Socket("127.0.0.1", port).use { s ->
                    val req = "CONNECT mac.localhost:3000 HTTP/1.1\r\nProxy-Authorization: $authHeader\r\n\r\nping"
                    s.getOutputStream().write(req.encodeToByteArray())
                    s.getOutputStream().flush()
                    s.getInputStream().readBytes().decodeToString()
                }
            }
            var connectRec: PreviewRecord? = null
            withTimeout(5_000) {
                while (connectRec == null) {
                    val recs = PreviewRecord.decode(upstreamBatches.receive())
                    connectRec = recs.firstOrNull { it.port == 3000 && it.data.decodeToString() == "ping" }
                }
            }
            val streamId = connectRec!!.stream
            proxy.receive(
                PreviewRecord.encodeBatch(
                    listOf(
                        PreviewRecord(streamId, 0, "pong".encodeToByteArray()),
                        PreviewRecord(streamId, 0, ByteArray(0)),
                    ),
                ),
            )
            val connectOut = connectClient.await()
            assertTrue(connectOut.startsWith("HTTP/1.1 200 Connection Established\r\n\r\n"), connectOut)
            assertTrue(connectOut.endsWith("pong"), connectOut)
        } finally {
            proxy.stop()
        }
    }

    @Test
    fun htmlDownloadReusesCachedBlocksInflatesDeflateAndRejectsMismatch() {
        val store = InMemoryLocalStore()
        val macId = randomDeviceId()
        val asset1 = randomDeviceId()
        val asset2 = randomDeviceId()

        val blockA = ByteArray(8192) { ('A'.code + (it % 26)).toByte() }
        val blockB = ByteArray(8192) { ('a'.code + (it % 26)).toByte() }
        val blockC = ByteArray(6000) { ('0'.code + (it % 10)).toByte() }
        val blockC2 = ByteArray(6000) { ('9'.code - (it % 10)).toByte() }

        fun buildMap(blocks: List<ByteArray>): ByteArray {
            val out = ByteArrayOutputStream()
            for (b in blocks) {
                out.write(ByteBuffer.allocate(4).putInt(b.size).array())
                out.write(sha256Bytes(b))
            }
            return out.toByteArray()
        }

        val v1Bytes = blockA + blockB + blockC
        val v1Map = buildMap(listOf(blockA, blockB, blockC))
        store.saveAsset(AssetKey(macId, asset1, null), v1Bytes, sha256Hex(v1Bytes))
        store.saveHtmlBlockMap(macId, asset1, v1Map)

        val v2Bytes = blockA + blockB + blockC2
        val v2Map = buildMap(listOf(blockA, blockB, blockC2))
        val download = HtmlDownload()
        val manifestReq = download.nextRequest(asset2)
        assertTrue(manifestReq.ranges.isEmpty())

        val step1 = download.receive(
            HtmlChunk(asset2, manifestReq.ticket, 0uL, 1uL, deflated = false, sha256 = sha256Hex(v2Bytes)),
            v2Map,
            macId,
            store,
        )
        assertTrue(step1 is HtmlDownload.Step.More)

        // Only the modified final block (blockC2) should be requested!
        val rangeReq = download.nextRequest(asset2)
        assertEquals(listOf(HtmlRange(start = blockA.size + blockB.size, size = blockC2.size)), rangeReq.ranges)

        val deflatedPayload = rawDeflate(blockC2)
        val step2 = download.receive(
            HtmlChunk(asset2, rangeReq.ticket, 0uL, 1uL, deflated = true),
            deflatedPayload,
            macId,
            store,
        )
        assertTrue(step2 is HtmlDownload.Step.Complete)
        assertArrayEquals(v2Bytes, (step2 as HtmlDownload.Step.Complete).bytes)

        // Tampered block data must throw IllegalArgumentException so engine falls back to AssetGet.
        val badDownload = HtmlDownload()
        val req1 = badDownload.nextRequest(asset2)
        badDownload.receive(
            HtmlChunk(asset2, req1.ticket, 0uL, 1uL, deflated = false, sha256 = sha256Hex(v2Bytes)),
            v2Map,
            macId,
            store,
        )
        val req2 = badDownload.nextRequest(asset2)
        assertThrows(IllegalArgumentException::class.java) {
            badDownload.receive(
                HtmlChunk(asset2, req2.ticket, 0uL, 1uL, deflated = false),
                ByteArray(blockC2.size) { 0x55 },
                macId,
                store,
            )
        }
    }

    @Test
    fun networkPathChangeClearsDirectUnreachableAndEchoProbeKeepsLiveSocket(): Unit = runBlocking {
        val broker = LoopbackMqttBroker()
        val macId = randomDeviceId()
        val vault = InMemoryVault()
        val store = InMemoryLocalStore()
        val p2m = ByteArray(KEY_BYTES) { (it + 11).toByte() }
        val m2p = ByteArray(KEY_BYTES) { (it + 41).toByte() }
        vault.saveBroker(BrokerConfig("127.0.0.1", 1883, 0, "u1", "p1", "https://relay.invalid", insecureLocal = true))
        vault.savePairing(PairedMacSecret(macId, "Work Mac", "mac-mini", m2p = m2p, p2m = p2m, kid = 1, pairedAtMs = 100L))
        val caps = Caps(newTask = true, interject = true, watch = true, localTransfer = true, binary = true)

        val offerCount = java.util.concurrent.atomic.AtomicInteger(0)
        var shouldFailDial = true
        val dialer = object : DirectDialer {
            override suspend fun dial(targets: List<DirectDialTarget>, allowLoopback: Boolean): DirectDialResult? = null
            override suspend fun dialOffer(offer: DirectOffer, allowLoopback: Boolean): DirectDialResult? {
                if (shouldFailDial) return null
                val target = DirectDialTarget.Host("10.0.0.5", offer.port)
                return DirectDialResult(
                    object : DirectConnection {
                        override val target: DirectDialTarget = target
                        override val lastReceivedElapsedMs: Long = 0L
                        override suspend fun readFrame(): ByteArray? {
                            awaitCancellation()
                        }
                        override suspend fun sendFrame(payload: ByteArray, priority: Boolean) = Unit
                        override fun setBackgroundKeepalive(enabled: Boolean) = Unit
                        override fun close() = Unit
                    },
                    target,
                )
            }
        }

        val engine = PhoneEngine(
            vault = vault,
            store = store,
            mqttFactory = { broker.makeClient(it) },
            directDialer = dialer,
            autoDirectAcceleration = true,
        )

        val macClient = broker.makeClient()
        macClient.connect(MqttConfig("127.0.0.1", 1883, 0, "u1", "p1", "mac-$macId", insecureLocal = true))
        macClient.subscribe(listOf(topicUp("u1", macId)))
        macClient.publish(
            topicPresence("u1", macId),
            WireCodec.json.encodeToString(Presence(1, System.currentTimeMillis() / 1000, "mac", e = "ep-1")).encodeToByteArray(),
            retain = true,
        )
        val macJob = launch {
            macClient.events.filterIsInstance<MqttEvent.Message>().collect { ev ->
                val frame = parseFrame(ev.payload)
                val opened = openMessage(p2m, ev.topic, frame)
                when (val msg = WireCodec.decode(opened.head)) {
                    is Hello -> {
                        val down = topicDown("u1", vault.phoneId)
                        val ack = HelloAck(msg.nonce, "ep-1", "Work Mac", caps, SlotInfo(true, false))
                        macClient.publish(down, sealMessage(m2p, down, macId, 1, WireCodec.plain(ack, System.currentTimeMillis())))
                        val snap = InboxSnapshot("ep-1", 1u, emptyList())
                        macClient.publish(down, sealMessage(m2p, down, macId, 1, WireCodec.plain(snap, System.currentTimeMillis())))
                    }
                    is DirectRequest -> if (!msg.close) {
                        offerCount.incrementAndGet()
                        val down = topicDown("u1", vault.phoneId)
                        val offer = DirectOffer(msg.id, listOf("10.0.0.5"), 45000, encodeBase64Url(ByteArray(32) { 7 }))
                        macClient.publish(down, sealMessage(m2p, down, macId, 1, WireCodec.plain(offer, System.currentTimeMillis())))
                    }
                    else -> Unit
                }
            }
        }

        try {
            engine.start()
            engine.setForeground(true)
            withTimeout(5_000) {
                engine.state.first { it.connection is ConnectionState.Connected && it.macs[macId]?.fullSynced == true }
            }
            // Initial attempt fails while on cellular -> Mac marked unreachable.
            withTimeout(5_000) {
                while (offerCount.get() < 1) delay(20)
            }
            delay(100)
            assertFalse(engine.state.value.macs.getValue(macId).directAccelerated)

            // Switching onto Wi-Fi network clears directAccelUnreachable, sends echo probe (survives), and accelerates!
            engine.onNetworkPathChanged(true, "1:C")
            shouldFailDial = false
            engine.onNetworkPathChanged(true, "2:W")

            withTimeout(5_000) {
                engine.state.first { it.macs[macId]?.directAccelerated == true }
            }
            assertTrue(offerCount.get() >= 2)
            assertTrue(engine.state.value.connection is ConnectionState.Connected)
        } finally {
            macJob.cancel()
            macClient.disconnect()
            engine.shutdown()
        }
    }
}
