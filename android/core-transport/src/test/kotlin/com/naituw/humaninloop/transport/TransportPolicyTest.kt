package com.naituw.humaninloop.transport

import com.naituw.humaninloop.protocol.topicDown
import com.naituw.humaninloop.protocol.topicPresence
import com.naituw.humaninloop.protocol.topicPresenceFilter
import kotlinx.coroutines.async
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withTimeout
import okhttp3.Protocol
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.Buffer
import okio.ByteString
import okio.ByteString.Companion.toByteString
import okio.Pipe
import okio.buffer
import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.io.IOException
import kotlin.random.Random

class TransportPolicyTest {
    private val config = MqttConfig("broker.example.com", 8883, 8084, "u", "test-password", "phone")
    private val presence = topicPresence("u", "phone")
    private val offline = """{"o":0,"r":"phone"}""".encodeToByteArray()
    private val online = """{"o":1,"r":"phone"}""".encodeToByteArray()

    @Test
    fun portZeroSkipsDisabledEndpointAndOverridesPreference() {
        val wss = config.copy(port = 0, wsPort = 443, preferredVia = MqttTransportVia.TLS)
        assertEquals(MqttTransportVia.WSS, firstVia(wss))
        assertEquals(MqttTransportVia.WSS, nextVia(wss, MqttTransportVia.WSS))
        val tls = config.copy(wsPort = 0, preferredVia = MqttTransportVia.WSS)
        assertEquals(MqttTransportVia.TLS, firstVia(tls))
        assertEquals(MqttTransportVia.TLS, nextVia(tls, MqttTransportVia.TLS))
        assertEquals(MqttTransportVia.TLS, firstVia(config))
        assertEquals(MqttTransportVia.WSS, nextVia(config, MqttTransportVia.TLS))
        assertEquals(MqttTransportVia.WSS, firstVia(config.copy(preferredVia = MqttTransportVia.WSS)))
        assertEquals(MqttTransportVia.TLS, nextVia(config, MqttTransportVia.WSS))
        assertThrows(IllegalArgumentException::class.java) { config.copy(port = 0, wsPort = 0) }
    }

    @Test
    fun plaintextRequiresOptInAndAnExactLoopbackNameOnBothPaths() {
        for (host in listOf("127.0.0.1", "localhost", "LOCALHOST", "::1")) {
            val secure = config.copy(host = host)
            assertEquals(MqttTransportVia.TLS, firstVia(secure))
            assertFalse(secure.plaintextAllowed)
            val local = secure.copy(insecureLocal = true)
            assertTrue(local.plaintextAllowed)
            assertEquals(MqttTransportVia.PLAINTEXT_LOOPBACK, firstVia(local))
            assertEquals(MqttTransportVia.WSS, firstVia(local.copy(port = 0)))
            assertEquals(MqttTransportVia.PLAINTEXT_LOOPBACK, nextVia(local, MqttTransportVia.WSS))
        }
        for (host in listOf("localhost.example.com", "127.0.0.1@other", "192.0.2.1", "broker.example.com")) {
            val remote = config.copy(host = host, insecureLocal = true, preferredVia = MqttTransportVia.PLAINTEXT_LOOPBACK)
            assertFalse(remote.plaintextAllowed)
            assertEquals(MqttTransportVia.TLS, firstVia(remote))
            assertEquals(MqttTransportVia.TLS, nextVia(remote, MqttTransportVia.WSS))
            assertEquals(MqttTransportVia.WSS, firstVia(remote.copy(port = 0)))
        }
        assertFalse(config.toString().contains(config.password))
    }

    @Test
    fun proactivePingsCannotLengthenNegotiatedInterval() {
        val foreground = config.copy(keepAliveSecs = 60, proactivePingIntervalSecs = 30)
        assertEquals(60, foreground.connectPacket().keepAliveSecs)
        assertEquals(30, foreground.pingInterval(foreground.proactivePingIntervalSecs))
        assertEquals(60, foreground.pingInterval(null))
        for (invalid in listOf(0, 61)) {
            assertThrows(IllegalArgumentException::class.java) { foreground.copy(proactivePingIntervalSecs = invalid) }
        }
    }

    @Test
    fun boundedJitterAndPermanentRefusalLatch() {
        val policy = ReconnectPolicy(Random(7))
        val delays = mutableSetOf<Long>()
        repeat(20) {
            for (base in listOf(1, 2, 4, 8, 16, 32, 64, 120, 120, 120)) {
                val delay = requireNotNull(policy.nextDelayMillis())
                assertTrue(delay in maxOf(1000L, base * 800L)..minOf(120000L, base * 1200L))
                if (base == 4) delays.add(delay)
            }
            policy.onConfigChanged()
        }
        assertTrue(delays.size > 1)
        assertNull(policy.nextDelayMillis(isPermanentAuthOrQuotaFailure = true))
        assertNull(policy.nextDelayMillis())
        policy.onConnected()
        assertNull(policy.nextDelayMillis())
        policy.onConfigChanged()
        assertTrue(requireNotNull(policy.nextDelayMillis()) in 1000L..1200L)
    }

    @Test
    fun shortConnectionsPreserveFailureBackoffUntilAStableSession() {
        var now = 0L
        val policy = ReconnectPolicy(Random(7)) { now }
        assertTrue(requireNotNull(policy.nextDelayMillis()) in 1000L..1200L)
        for (base in listOf(2, 4, 8)) {
            policy.onConnected()
            now += 29_999_000_000L
            assertTrue(requireNotNull(policy.nextDelayMillis()) in base * 800L..base * 1200L)
        }
        policy.onConnected()
        now += 30_000_000_000L
        assertTrue(requireNotNull(policy.nextDelayMillis()) in 1000L..1200L)
    }

    @Test
    fun reservationsConsumeBurstAndRefillAgainstMonotonicTime() {
        var now = 0L
        val bucket = TokenBucket { now }
        repeat(10) { assertEquals(0L, bucket.reserveMillis()) }
        assertEquals(167L, bucket.reserveMillis())
        assertEquals(334L, bucket.reserveMillis())
        now += 500_000_000L
        assertEquals(0L, bucket.reserveMillis())
        assertEquals(167L, bucket.reserveMillis())
        now += 10_000_000_000L
        repeat(10) { assertEquals(0L, bucket.reserveMillis()) }
        assertEquals(167L, bucket.reserveMillis())
    }

    @Test
    fun priorityPromotesAnEntireTopicInFifoOrder() {
        fun item(topic: String, id: Int, priority: Boolean = false) =
            QueuedPublish(MqttPacket.Publish(topic, byteArrayOf(), packetId = id), priority)

        val pending = mutableListOf(item("a", 1), item("b", 2), item("b", 3, true), item("c", 4, true))
        val ids = buildList {
            while (pending.isNotEmpty()) {
                val packet = MqttPackets.decode(pending.removeAt(pending.nextIndex()).bytes) as MqttPacket.Publish
                add(packet.packetId)
            }
        }
        assertEquals(listOf(2, 3, 4, 1), ids)
    }

    @Test
    fun topicWildcardsRespectEmptyLevelsParentsAndSystemTopics() {
        assertTrue(topicMatches("a/+", "a/"))
        assertFalse(topicMatches("a/+", "a"))
        assertFalse(topicMatches("a/+", "a/b/c"))
        assertTrue(topicMatches("a/#", "a"))
        assertTrue(topicMatches("a/+/c", "a//c"))
        assertFalse(topicMatches("#", "\$SYS/count"))
        assertTrue(topicMatches("\$SYS/#", "\$SYS/count"))
    }

    private suspend fun MqttClient.nextEvent() = withTimeout(3000) { events.first() }

    private suspend fun MqttClient.start(settings: MqttConfig) {
        connect(settings)
        assertEquals(MqttEvent.Connected(MqttTransportVia.PLAINTEXT_LOOPBACK), nextEvent())
    }

    private suspend fun MqttClient.expectMessage(topic: String, bytes: ByteArray, retained: Boolean) {
        val event = nextEvent() as MqttEvent.Message
        assertEquals(topic, event.topic)
        assertArrayEquals(bytes, event.payload)
        assertEquals(retained, event.retained)
    }

    @Test
    fun loopbackPubAckRetainedReplayDeletionAndOverlappingFilters() = runBlocking {
        val broker = LoopbackMqttBroker()
        val sent = mutableListOf<MqttTraffic>()
        val received = mutableListOf<MqttTraffic>()
        val phone = broker.makeClient { sent.add(it) }
        val mac = broker.makeClient { received.add(it) }
        phone.start(config)
        mac.start(config.copy(clientId = "mac"))
        assertTrue(mac.subscribe(listOf("ah/u/#", topicPresenceFilter("u"))))
        val input = online.copyOf()
        val id = requireNotNull(phone.publish(presence, input, retain = true))
        input.fill(0)
        assertEquals(MqttEvent.PubAck(id), phone.nextEvent())
        mac.expectMessage(presence, online, retained = false)
        assertEquals(listOf(MqttTraffic(bytesOut = online.size.toLong(), msgsOut = 1)), sent)
        assertEquals(listOf(MqttTraffic(bytesIn = online.size.toLong(), msgsIn = 1)), received)
        assertTrue(mac.unsubscribe(listOf("ah/u/#", topicPresenceFilter("u"))))
        phone.publish(topicDown("u", "phone"), byteArrayOf(1))
        assertTrue(mac.subscribe(topicPresenceFilter("u")))
        mac.expectMessage(presence, online, retained = true)
        phone.publish(presence, byteArrayOf(), retain = true)
        mac.expectMessage(presence, byteArrayOf(), retained = false)
        assertNull(broker.retainedPayload(presence))
        mac.disconnect()
        assertTrue(mac.nextEvent() is MqttEvent.Disconnected)
    }

    @Test
    fun loopbackWaitsForReceiptWithoutConsumingThePubAckEvent() = runBlocking {
        val broker = LoopbackMqttBroker(mapOf(config.username to config.password))
        val phone = broker.makeClient()
        val mac = broker.makeClient()
        phone.start(config)
        mac.start(config.copy(clientId = "mac"))
        mac.subscribe(presence)
        assertTrue(phone.publishAndAwaitAck(presence, online, retained = true, priority = true))
        assertEquals(MqttEvent.PubAck(1), phone.nextEvent())
        mac.expectMessage(presence, online, retained = false)
        assertArrayEquals(online, broker.retainedPayload(presence))
        assertFalse(phone.publishAndAwaitAck("ah/another/s/x", online))
        assertFalse(phone.publishAndAwaitAck(presence, offline, timeoutMs = 0))
        phone.drop()
        assertFalse(phone.publishAndAwaitAck(presence, offline))
    }

    @Test
    fun loopbackAbruptDropRetainsWillAndCleanDisconnectDiscardsIt() = runBlocking {
        val broker = LoopbackMqttBroker()
        val phone = broker.makeClient()
        val mac = broker.makeClient()
        val settings = config.copy(willTopic = presence, willPayload = offline)
        mac.start(config.copy(clientId = "mac"))
        mac.subscribe("ah/u/#")
        phone.start(settings)
        phone.subscribe("ah/u/#")
        phone.drop()
        assertTrue(phone.nextEvent() is MqttEvent.Disconnected)
        assertNull(phone.publish(presence, online))
        mac.expectMessage(presence, offline, retained = false)
        assertArrayEquals(offline, broker.retainedPayload(presence))
        phone.start(settings)
        val id = requireNotNull(phone.publish(presence, online, retain = true))
        assertEquals(MqttEvent.PubAck(id), phone.nextEvent())
        mac.expectMessage(presence, online, retained = false)
        phone.disconnect()
        assertArrayEquals(online, broker.retainedPayload(presence))
        mac.disconnect()
        assertTrue(mac.nextEvent() is MqttEvent.Disconnected)
    }

    @Test
    fun loopbackAuthenticationAclAndClientTakeover() = runBlocking {
        val broker = LoopbackMqttBroker(mapOf(config.username to config.password))
        val phone = broker.makeClient()
        phone.connect(config.copy(password = "rejected"))
        assertTrue((phone.nextEvent() as MqttEvent.Disconnected).isPermanentAuthOrQuotaFailure)
        phone.start(config.copy(willTopic = presence, willPayload = offline))
        assertFalse(phone.subscribe("ah/another/#"))
        assertNull(phone.publish("ah/another/s/x", online))
        val replacement = broker.makeClient()
        replacement.start(config)
        assertTrue(phone.nextEvent() is MqttEvent.Disconnected)
        replacement.subscribe(presence)
        replacement.expectMessage(presence, offline, retained = true)
    }

    /** Drive real client sessions and their reader/writer coroutines without a socket or a broker thread. */
    private class ScriptedLink(code: Int = 0) : MqttLink {
        private val pipe = Pipe(MAX_MQTT_PACKET_BYTES.toLong())
        private val outgoing = Channel<MqttPacket>(Channel.UNLIMITED)
        override val source = pipe.source.buffer()
        var closed = false
            private set

        init {
            send(MqttPacket.ConnAck(code))
        }

        override fun write(bytes: ByteArray) {
            outgoing.trySend(MqttPackets.decode(bytes))
        }

        fun send(vararg packets: MqttPacket) {
            val buffer = Buffer()
            for (packet in packets) buffer.write(MqttPackets.encode(packet))
            pipe.sink.write(buffer, buffer.size)
        }

        suspend fun nextPacket() = withTimeout(3000) { outgoing.receive() }

        fun eof() = pipe.sink.close()

        override fun close() {
            closed = true
            pipe.cancel()
        }
    }

    @Test
    fun onlyConnAckFourAndFiveStopReconnects() = runBlocking {
        for (code in 1..5) {
            val rejected = ScriptedLink(code)
            val attempts = mutableListOf<MqttTransportVia>()
            val client = RealMqttClient({ _, via ->
                attempts.add(via)
                rejected
            }, {})
            val permanent = code == 4 || code == 5
            client.connect(if (permanent) config else config.copy(wsPort = 0))
            val event = client.nextEvent() as MqttEvent.Disconnected
            assertEquals(permanent, event.isPermanentAuthOrQuotaFailure)
            assertEquals(permanent, ReconnectPolicy().nextDelayMillis(event.isPermanentAuthOrQuotaFailure) == null)
            assertEquals(listOf(MqttTransportVia.TLS), attempts)
            assertTrue(rejected.closed)
            assertNull(client.lastSuccessfulVia)
        }
    }

    @Test
    fun realClientRemembersTheWorkingTransport() = runBlocking {
        val attempts = mutableListOf<MqttTransportVia>()
        val client = RealMqttClient({ _, via ->
            attempts.add(via)
            if (via == MqttTransportVia.TLS) throw IOException("Port unavailable")
            ScriptedLink()
        }, {})
        repeat(2) {
            client.connect(config)
            assertEquals(MqttEvent.Connected(MqttTransportVia.WSS), client.nextEvent())
            assertEquals(MqttTransportVia.WSS, client.lastSuccessfulVia)
            client.disconnect()
            assertTrue(client.nextEvent() is MqttEvent.Disconnected)
        }
        assertEquals(listOf(MqttTransportVia.TLS, MqttTransportVia.WSS, MqttTransportVia.WSS), attempts)
    }

    @Test
    fun subAckTimeoutInterruptsSubscriptionAndAllowsBackoff() = runTest {
        val link = ScriptedLink()
        val client = RealMqttClient({ _, _ -> link }, {})
        client.connect(config)
        assertTrue(client.nextEvent() is MqttEvent.Connected)
        // The test scheduler advances the SUBACK deadline without sleeping or using a socket.
        val failure = runCatching { client.subscribe(presence) }.exceptionOrNull()
        assertTrue(failure is IOException)
        val event = client.nextEvent() as MqttEvent.Disconnected
        assertEquals("Subscription acknowledgement timed out", event.reason)
        assertFalse(event.isPermanentAuthOrQuotaFailure)
        assertTrue(ReconnectPolicy().nextDelayMillis(event.isPermanentAuthOrQuotaFailure) != null)
        assertTrue(link.closed)
    }

    @Test
    fun socketEofAndNetworkLossReleaseBothWaitersAndAllowBackoff() = runBlocking {
        for (eof in listOf(true, false)) {
            val link = ScriptedLink()
            val traffic = mutableListOf<MqttTraffic>()
            val client = RealMqttClient({ _, _ -> link }, { traffic.add(it) })
            client.connect(config)
            assertTrue(client.nextEvent() is MqttEvent.Connected)
            assertTrue(link.nextPacket() is MqttPacket.Connect)
            val publishing = async { client.publishAndAwaitAck(presence, online) }
            assertTrue(link.nextPacket() is MqttPacket.Publish)
            val subscribing = async { runCatching { client.subscribe(presence) }.exceptionOrNull() }
            assertTrue(link.nextPacket() is MqttPacket.Subscribe)
            if (eof) link.eof() else link.close()
            assertTrue(withTimeout(3000) { subscribing.await() } is IOException)
            assertFalse(withTimeout(3000) { publishing.await() })
            val event = client.nextEvent() as MqttEvent.Disconnected
            assertFalse(event.isPermanentAuthOrQuotaFailure)
            assertTrue(ReconnectPolicy().nextDelayMillis(event.isPermanentAuthOrQuotaFailure) != null)
            assertTrue(traffic.isEmpty())
            assertNull(client.publish(presence, online))
            assertFalse(client.publishAndAwaitAck(presence, online))
        }
    }

    @Test
    fun latePubAckStillCountsButCannotConfirmAnotherPublication() = runBlocking {
        val link = ScriptedLink()
        val traffic = mutableListOf<MqttTraffic>()
        val client = RealMqttClient({ _, _ -> link }, { traffic.add(it) })
        client.connect(config)
        assertTrue(client.nextEvent() is MqttEvent.Connected)
        assertTrue(link.nextPacket() is MqttPacket.Connect)
        try {
            assertFalse(client.publishAndAwaitAck(presence, offline, timeoutMs = 20))
            val first = link.nextPacket() as MqttPacket.Publish
            val firstId = requireNotNull(first.packetId)
            val waiting = async { client.publishAndAwaitAck(presence, online, retained = true, priority = true) }
            val second = link.nextPacket() as MqttPacket.Publish
            assertTrue(second.retained)
            val secondId = requireNotNull(second.packetId)
            assertTrue(firstId != secondId)
            link.send(MqttPacket.PubAck(firstId))
            assertEquals(MqttEvent.PubAck(firstId), client.nextEvent())
            assertFalse(waiting.isCompleted)
            link.send(MqttPacket.PubAck(secondId))
            assertTrue(withTimeout(3000) { waiting.await() })
            assertEquals(MqttEvent.PubAck(secondId), client.nextEvent())
            assertEquals(
                listOf(
                    MqttTraffic(bytesOut = offline.size.toLong(), msgsOut = 1),
                    MqttTraffic(bytesOut = online.size.toLong(), msgsOut = 1),
                ),
                traffic,
            )
        } finally {
            client.disconnect()
        }
    }

    private class TestWebSocket(private val protocol: String = "mqtt") : WebSocket.Factory, WebSocket {
        lateinit var upgrade: Request
        lateinit var listener: WebSocketListener
        var sent: ByteString? = null

        override fun newWebSocket(request: Request, listener: WebSocketListener): WebSocket {
            upgrade = request
            this.listener = listener
            val response = Response.Builder()
                .request(request)
                .protocol(Protocol.HTTP_1_1)
                .code(101)
                .message("Switching Protocols")
                .header("Sec-WebSocket-Protocol", protocol)
                .build()
            listener.onOpen(this, response)
            return this
        }

        override fun request() = upgrade
        override fun queueSize() = 0L
        override fun send(text: String) = error("Unexpected WebSocket text")
        override fun send(bytes: ByteString): Boolean {
            sent = bytes
            return true
        }

        override fun close(code: Int, reason: String?) = true
        override fun cancel() = Unit
    }

    @Test
    fun webSocketNegotiatesMqttAndStreamsBinaryMessagesAcrossBoundaries() = runBlocking {
        val socket = TestWebSocket()
        val link = WebSocketLink().open(config.copy(insecureLocal = true), socket)
        assertEquals("https://broker.example.com:8084/mqtt", socket.upgrade.url.toString())
        assertEquals("mqtt", socket.upgrade.header("Sec-WebSocket-Protocol"))
        val ack = MqttPackets.encode(MqttPacket.ConnAck(0))
        val ping = MqttPackets.encode(MqttPacket.PingResp)
        socket.listener.onMessage(socket, ack.copyOfRange(0, 1).toByteString())
        socket.listener.onMessage(socket, (ack.copyOfRange(1, ack.size) + ping).toByteString())
        assertEquals(MqttPacket.ConnAck(0), MqttPackets.read(link.source))
        assertEquals(MqttPacket.PingResp, MqttPackets.read(link.source))
        val message = MqttPackets.encode(MqttPacket.PingReq)
        link.write(message)
        assertEquals(message.toByteString(), socket.sent)
        link.close()
        val local = config.copy(host = "::1", port = 0, insecureLocal = true)
        WebSocketLink().open(local, socket).close()
        assertEquals("http://[::1]:8084/mqtt", socket.upgrade.url.toString())
    }

    @Test
    fun webSocketRejectsWrongSubprotocolBeforeSendingCredentials() {
        val socket = TestWebSocket("other")
        assertThrows(IOException::class.java) { runBlocking { WebSocketLink().open(config, socket) } }
        assertNull(socket.sent)
    }

    @Test
    fun realSessionAccountsOnceOnPubAckAndAcknowledgesIncomingQosOne() = runBlocking {
        val link = ScriptedLink()
        val traffic = mutableListOf<MqttTraffic>()
        val client = RealMqttClient({ _, _ -> link }, { traffic.add(it) })
        client.connect(config.copy(proactivePingIntervalSecs = 30))
        try {
            assertEquals(MqttEvent.Connected(MqttTransportVia.TLS), client.nextEvent())
            assertEquals(60, (link.nextPacket() as MqttPacket.Connect).keepAliveSecs)
            client.setProactivePingIntervalSecs(null)
            val subscribing = async { client.subscribe(listOf("a", "b")) }
            val sub = link.nextPacket() as MqttPacket.Subscribe
            link.send(MqttPacket.SubAck(sub.packetId, listOf(1, 0x80)))
            assertFalse(subscribing.await())
            val unsubscribing = async { client.unsubscribe("a") }
            val unsub = link.nextPacket() as MqttPacket.Unsubscribe
            link.send(MqttPacket.UnsubAck(unsub.packetId))
            assertTrue(unsubscribing.await())
            val id = requireNotNull(client.publish(presence, online, retain = true))
            val publish = link.nextPacket() as MqttPacket.Publish
            assertEquals(id, publish.packetId)
            assertTrue(publish.retained)
            assertTrue(traffic.isEmpty())
            link.send(
                MqttPacket.PubAck(id),
                MqttPacket.PubAck(id),
                MqttPacket.Publish("qos0", byteArrayOf(1)),
                MqttPacket.Publish(presence, offline, retained = true, packetId = 99),
            )
            assertEquals(MqttEvent.PubAck(id), client.nextEvent())
            client.expectMessage("qos0", byteArrayOf(1), retained = false)
            client.expectMessage(presence, offline, retained = true)
            assertEquals(MqttPacket.PubAck(99), link.nextPacket())
            assertEquals(
                listOf(
                    MqttTraffic(bytesOut = online.size.toLong(), msgsOut = 1),
                    MqttTraffic(bytesIn = 1, msgsIn = 1),
                    MqttTraffic(bytesIn = offline.size.toLong(), msgsIn = 1),
                ),
                traffic,
            )
        } finally {
            client.disconnect()
        }
        assertEquals(MqttPacket.Disconnect, link.nextPacket())
        assertTrue(link.closed)
        assertTrue(client.nextEvent() is MqttEvent.Disconnected)
        assertNull(client.publish(presence, offline))
    }

    @Test
    fun probeAliveSkipsWhenRecentlyActiveRepliesOnPingRespAndFailsDeadSession() = runBlocking {
        var nowMs = 1_000L
        var wakeLocks = 0
        val link = ScriptedLink()
        val client = RealMqttClient(
            openLink = { _, _ -> link },
            onTraffic = {},
            elapsedRealtimeMs = { nowMs },
            acquireWakeLock = {
                wakeLocks++
                AutoCloseable {}
            },
        )
        client.connect(config)
        assertEquals(MqttEvent.Connected(MqttTransportVia.TLS), client.nextEvent())
        assertTrue(link.nextPacket() is MqttPacket.Connect)

        // Within minIdleMs, probeAlive returns true without emitting a PINGREQ.
        nowMs = 5_000L
        assertTrue(client.probeAlive(timeoutMs = 500L, minIdleMs = 15_000L))
        assertEquals(0, wakeLocks)

        // Past minIdleMs, probeAlive sends PINGREQ, holds a wake lock, and succeeds on PINGRESP.
        nowMs = 25_000L
        val healthy = async { client.probeAlive(timeoutMs = 1_000L, minIdleMs = 15_000L) }
        assertEquals(MqttPacket.PingReq, link.nextPacket())
        link.send(MqttPacket.PingResp)
        assertTrue(healthy.await())
        assertTrue(wakeLocks >= 1)

        // Without a PINGRESP within timeoutMs, probeAlive closes the dead session promptly.
        nowMs = 60_000L
        val stale = async { client.probeAlive(timeoutMs = 120L, minIdleMs = 15_000L) }
        assertEquals(MqttPacket.PingReq, link.nextPacket())
        assertFalse(stale.await())
        assertTrue(link.closed)
        val event = client.nextEvent() as MqttEvent.Disconnected
        assertEquals("PINGRESP timed out", event.reason)
    }

    @Test
    fun disconnectImmediatelyClosesLinkWithoutSendingDisconnectPacket() = runBlocking {
        val link = ScriptedLink()
        val client = RealMqttClient({ _, _ -> link }, {})
        client.connect(config)
        assertEquals(MqttEvent.Connected(MqttTransportVia.TLS), client.nextEvent())
        assertTrue(link.nextPacket() is MqttPacket.Connect)
        client.disconnectImmediately()
        assertTrue(link.closed)
        assertTrue(client.nextEvent() is MqttEvent.Disconnected)
        assertNull(client.publish(presence, offline))
    }
}
