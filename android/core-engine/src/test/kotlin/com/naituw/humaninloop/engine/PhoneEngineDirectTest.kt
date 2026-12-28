package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.*
import com.naituw.humaninloop.transport.*
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.*
import kotlinx.serialization.json.jsonObject
import org.junit.jupiter.api.Assertions.*
import org.junit.jupiter.api.Test
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.IOException
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket

class PhoneEngineDirectTest {
    private class FakeDirectMac(
        val macId: String = randomDeviceId(),
        val macName: String = "Studio Mac",
        val relayUrl: String = "https://relay.example.com/askhuman",
        var fixedHost: String? = "studio.example",
        var hosts: List<String> = listOf("127.0.0.1"),
    ) {
        val server = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
        val port get() = server.localPort
        val ticketId = randomTicketId()
        val ticketSecret = ByteArray(32) { 9 }
        val macKeyPair = X25519KeyPair()
        val ticket = ticketKey(ticketSecret, ticketId)
        val caps = Caps(
            newTask = true, interject = true, watch = true,
            bgMqttPush = true, pushProbe = true, unifiedPush = true,
            trafficUsage = false, binary = true,
        )
        var pairKeys: PairKeys? = null
        var phoneId: String? = null
        val received = Channel<Pair<WireMessage, ByteArray?>>(Channel.UNLIMITED)

        @Volatile var currentSocket: Socket? = null
        private var currentOut: DataOutputStream? = null

        fun pairCode(
            nowSec: Long = System.currentTimeMillis() / 1000,
            advertisedPort: Int = port,
            advertisedHosts: List<String> = hosts,
            advertisedFixedHost: String? = null,
        ): String = PairCode(
            host = "",
            port = 0,
            wsPort = 0,
            username = DIRECT_USER,
            password = "",
            relayUrl = relayUrl,
            macId = macId,
            macName = macName,
            ticketId = ticketId,
            ticketSecret = encodeBase64Url(ticketSecret),
            macPubKey = encodeBase64Url(macKeyPair.publicKey),
            expiresAt = nowSec + 300,
            directMode = true,
            directHosts = advertisedHosts,
            directPort = advertisedPort,
            directFixedHost = advertisedFixedHost,
        ).encode()

        suspend fun acceptAndPair(scope: CoroutineScope, approve: Boolean = true): Job = scope.launch(Dispatchers.IO) {
            val socket = server.accept()
            currentSocket = socket
            val input = DataInputStream(socket.getInputStream())
            val output = DataOutputStream(socket.getOutputStream())
            currentOut = output

            val pairTopic = topicPair(DIRECT_USER, ticketId)
            val frame = parseFrame(readRaw(input))
            assertEquals(KID_TICKET, frame.kid)
            val req = WireCodec.decode(openMessage(ticket, pairTopic, frame).head) as PairRequest
            phoneId = req.phoneId
            val phonePub = decodeBase64Url(req.ek)
            val keys = derivePairKeys(
                macKeyPair.sharedSecret(phonePub), ticketSecret, macId, req.phoneId, ticketId, macKeyPair.publicKey, phonePub,
            )
            pairKeys = keys

            writeRaw(output, sealMessage(ticket, pairTopic, macId, KID_TICKET, WireCodec.plain(PairPending(macId), System.currentTimeMillis())))
            if (!approve) {
                writeRaw(output, sealMessage(ticket, pairTopic, macId, KID_TICKET, WireCodec.plain(PairReject("denied"), System.currentTimeMillis())))
                socket.close()
                return@launch
            }
            val down = topicDown(DIRECT_USER, req.phoneId)
            writeRaw(output, sealMessage(keys.m2p, down, macId, KID_PAIR, WireCodec.plain(PairAccept(macId, macName, caps), System.currentTimeMillis())))

            val up = topicUp(DIRECT_USER, macId)
            val doneFrame = parseFrame(readRaw(input))
            val done = WireCodec.decode(openMessage(keys.p2m, up, doneFrame).head) as PairDone
            received.trySend(done to null)
            serveLoop(socket, input, output, keys, req.phoneId)
        }

        suspend fun acceptReconnect(scope: CoroutineScope): Job = scope.launch(Dispatchers.IO) {
            val socket = server.accept()
            currentSocket = socket
            val input = DataInputStream(socket.getInputStream())
            val output = DataOutputStream(socket.getOutputStream())
            currentOut = output
            serveLoop(socket, input, output, pairKeys!!, phoneId!!)
        }

        private fun serveLoop(socket: Socket, input: DataInputStream, output: DataOutputStream, keys: PairKeys, phone: String) {
            val up = topicUp(DIRECT_USER, macId)
            val down = topicDown(DIRECT_USER, phone)
            try {
                while (true) {
                    val bytes = readRaw(input)
                    val frame = parseFrame(bytes)
                    val opened = openMessage(keys.p2m, up, frame)
                    val msg = WireCodec.decode(opened.head)
                    val blob = (opened as? OpenedMessage.Blob)?.bytes
                    received.trySend(msg to blob)
                    when (msg) {
                        is Hello -> {
                            val deferred = msg.deferSync && msg.bgMqttPush
                            val ack = HelloAck(
                                nonce = msg.nonce,
                                epoch = "ep-direct-1",
                                macName = macName,
                                caps = caps,
                                slot = SlotInfo(active = true, autoActivation = false),
                                syncDeferred = deferred,
                                directHosts = hosts,
                                directPort = port,
                                directFixedHost = fixedHost,
                            )
                            writeRaw(output, sealMessage(keys.m2p, down, macId, KID_PAIR, WireCodec.plain(ack, System.currentTimeMillis())))
                            if (!deferred) {
                                writeRaw(output, sealMessage(keys.m2p, down, macId, KID_PAIR, WireCodec.plain(InboxSnapshot("ep-direct-1", 1u, emptyList()), System.currentTimeMillis())))
                                writeRaw(output, sealMessage(keys.m2p, down, macId, KID_PAIR, WireCodec.plain(AgentsSnapshot("ep-direct-1", 1u, emptyList()), System.currentTimeMillis())))
                            }
                        }
                        is Ping -> {
                            writeRaw(output, sealMessage(keys.m2p, down, macId, KID_PAIR, WireCodec.plain(Pong(msg.t), System.currentTimeMillis())))
                        }
                        is AnswerSubmit -> {
                            val ack = AnswerAck(msg.clientMsgId, msg.requestId, "accepted")
                            writeRaw(output, sealMessage(keys.m2p, down, macId, KID_PAIR, WireCodec.plain(ack, System.currentTimeMillis())))
                        }
                        is PushRegister -> {
                            val st = PushState("ok", msg.provider, verified = false, regGeneration = 1u)
                            writeRaw(output, sealMessage(keys.m2p, down, macId, KID_PAIR, WireCodec.plain(st, System.currentTimeMillis())))
                        }
                        is PushProbeAck -> {
                            val st = PushState("ok", "unifiedpush", verified = true, regGeneration = msg.regGeneration, probeStatus = "verified")
                            writeRaw(output, sealMessage(keys.m2p, down, macId, KID_PAIR, WireCodec.plain(st, System.currentTimeMillis())))
                        }
                        else -> Unit
                    }
                }
            } catch (_: IOException) {
                // Socket closed by client or test.
            } finally {
                runCatching { socket.close() }
            }
        }

        fun sendToPhone(message: WireMessage) {
            val out = currentOut ?: error("Not connected")
            val down = topicDown(DIRECT_USER, phoneId!!)
            writeRaw(out, sealMessage(pairKeys!!.m2p, down, macId, KID_PAIR, WireCodec.plain(message, System.currentTimeMillis())))
        }

        private fun readRaw(input: DataInputStream): ByteArray {
            while (true) {
                val len = input.readInt()
                if (len == 0) continue
                val buf = ByteArray(len)
                input.readFully(buf)
                return buf
            }
        }

        @Synchronized
        private fun writeRaw(output: DataOutputStream, bytes: ByteArray) {
            output.writeInt(bytes.size)
            output.write(bytes)
            output.flush()
        }

        fun close() {
            runCatching { currentSocket?.close() }
            runCatching { server.close() }
        }
    }

    private suspend fun PhoneEngine.awaitState(timeoutMs: Long = 5_000L, predicate: (EngineState) -> Boolean): EngineState =
        withTimeout(timeoutMs) { state.first(predicate) }

    @Test
    fun pureDirectPairSyncAnswerEndpointRefreshAndBackgroundKeepalive() = runBlocking {
        val mac = FakeDirectMac(fixedHost = "updated.example")
        val vault = InMemoryVault()
        val store = InMemoryLocalStore()
        var mqttCreated = 0
        val engine = PhoneEngine(
            vault = vault,
            store = store,
            mqttFactory = {
                mqttCreated++
                error("Broker MQTT must never be created in Pure Direct Mode")
            },
            directDialer = RealDirectDialer(connectTimeoutMs = 2_000L),
            allowDirectLoopback = true,
        )
        try {
            engine.start()
            engine.setForeground(true)

            val serverJob = mac.acceptAndPair(this)
            engine.startPairing(mac.pairCode(advertisedFixedHost = "initial.example"))

            val synced = engine.awaitState {
                it.pairing?.stage == PairingStage.DONE &&
                    it.macs[mac.macId]?.online == true &&
                    it.macs[mac.macId]?.fullSynced == true
            }
            assertEquals(0, mqttCreated)
            assertNull(vault.broker)
            assertEquals(ConnectionState.Connected(MqttTransportVia.DIRECT), synced.connection)
            assertTrue(synced.macs.getValue(mac.macId).isDirect)
            // HelloAck refreshed fixedHost from initial.example -> updated.example.
            assertEquals("updated.example", vault.pairing(mac.macId)?.direct?.fixedHost)
            assertEquals(mac.port, vault.pairing(mac.macId)?.direct?.port)

            // Deliver a request and submit an answer completely over Direct TCP.
            val reqView = RequestView(
                id = "req-1",
                kind = "ask",
                createdAt = System.currentTimeMillis(),
                agent = AgentRef("codex", "Agent"),
                project = ProjectRef("p1", "Proj"),
                source = "cli",
                contentHash = "hash-1",
                ask = AskView(
                    isMarkdown = false,
                    message = MessageView("Choose?", emptyList()),
                    questions = emptyList(),
                    selectOnly = false,
                    single = true,
                ),
            )
            mac.sendToPhone(RequestNew(2u, reqView, full = true))
            engine.awaitState { it.inbox.any { item -> item.requestId == "req-1" } }
            engine.submitAnswer(mac.macId, "req-1", listOf(AnswerItem(q = 0, text = "Go")))
            engine.awaitState { it.outbox.isEmpty() }

            // Enable BG_MQTT and move to background: direct socket stays open with deferred background hello!
            engine.setDeliveryMode(DeliveryMode.BG_MQTT)
            engine.setForeground(false)
            engine.awaitState {
                val m = it.macs[mac.macId]
                m != null && m.online && m.syncDeferred
            }
            // Background ping/pong liveness probe succeeds over Direct TCP.
            assertTrue(engine.probeConnection(timeoutMs = 3_000L, minIdleMs = 0L))

            // Background PushDeliver arrives and triggers PushAck over Direct TCP.
            val push = PushDeliver(
                eventId = randomEventId(),
                kind = "ask",
                collapseId = "req-bg",
                payload = PushPlain("ask", mac.macName, "Agent", "Proj", "Background ping", System.currentTimeMillis(), rid = "req-bg"),
            )
            val notified = async(start = CoroutineStart.UNDISPATCHED) {
                engine.events.filterIsInstance<EngineEvent.NotificationReceived>().first()
            }
            mac.sendToPhone(push)
            assertEquals(push.eventId, withTimeout(3_000L) { notified.await().deliver.eventId })
            val ackMsg = withTimeout(3_000L) {
                var found: PushAck? = null
                while (found == null) {
                    val (m, _) = mac.received.receive()
                    if (m is PushAck) found = m
                }
                found
            }
            assertEquals(push.eventId, ackMsg.eventId)

            // Returning to foreground restores full sync.
            engine.setForeground(true)
            engine.awaitState {
                val m = it.macs[mac.macId]
                m != null && m.online && !m.syncDeferred && m.fullSynced
            }

            serverJob.cancel()
        } finally {
            engine.shutdown()
            mac.close()
        }
    }

    @Test
    fun directBrowserUnblocksPairingWhenCachedHostsUnreachableAndUnifiedPushProbeFlushes() = runBlocking {
        val mac = FakeDirectMac(hosts = listOf("127.0.0.1"))
        val browserFlow = MutableStateFlow<Map<String, DiscoveredDirectService>>(emptyMap())
        val browser = object : DirectBrowser {
            override fun browse(): Flow<Map<String, DiscoveredDirectService>> = browserFlow
        }
        val vault = InMemoryVault()
        val store = InMemoryLocalStore()
        val engine = PhoneEngine(
            vault = vault,
            store = store,
            directDialer = RealDirectDialer(connectTimeoutMs = 1_500L),
            directBrowser = browser,
            allowDirectLoopback = true,
        )
        try {
            engine.start()
            engine.setForeground(true)
            val serverJob = mac.acceptAndPair(this)

            // Start pairing with an unreachable port and no hosts so only NSD discovery can reach it.
            engine.startPairing(mac.pairCode(advertisedPort = 1, advertisedHosts = emptyList()))
            delay(150)
            browserFlow.value = mapOf(mac.macId to DiscoveredDirectService(mac.macId, "127.0.0.1", mac.port))

            engine.awaitState { it.macs[mac.macId]?.online == true && it.macs[mac.macId]?.fullSynced == true }

            // UnifiedPush registration + direct probe ACK flush clears PendingProbeAck without MQTT PubAck.
            engine.setDeliveryMode(DeliveryMode.UNIFIED_PUSH)
            engine.registerPushHandle(
                provider = "unifiedpush",
                handle = "https://push.example/up/topic",
                env = "prod",
                expiresAtSec = System.currentTimeMillis() / 1000 + 3600,
                tokenDigest = "digest",
                relayUrl = UNIFIED_PUSH_VAULT_KEY,
                p256dh = encodeBase64Url(ByteArray(65) { 4 }),
                auth = encodeBase64Url(ByteArray(16) { 5 }),
            )
            engine.awaitState { it.macs[mac.macId]?.pushState?.provider == "unifiedpush" }

            vault.savePendingProbeAck(PendingProbeAck(mac.macId, "nonce-direct", 1L, System.currentTimeMillis(), wasBackgroundLocked = true))
            engine.flushPendingProbeAcks()
            engine.awaitState { it.macs[mac.macId]?.pushState?.verified == true }
            assertTrue(vault.pendingProbeAcks.isEmpty())

            serverJob.cancel()
        } finally {
            engine.shutdown()
            mac.close()
        }
    }

    @Test
    fun mixedModeRunsDirectMacAndBrokerMacSimultaneously() = runBlocking {
        val directMac = FakeDirectMac(macName = "Direct Studio")
        val brokerMacId = randomDeviceId()
        val loopbackBroker = LoopbackMqttBroker()
        val vault = InMemoryVault()
        val store = InMemoryLocalStore()
        // Pre-seed one Broker Mac in the vault, then pair a Direct Mac alongside it.
        val brokerCfg = BrokerConfig("127.0.0.1", 1883, 0, "demo", "secret", "https://relay.example.com/askhuman", insecureLocal = true)
        vault.saveBroker(brokerCfg)
        val brokerKeys = PairKeys(ByteArray(32) { 1 }, ByteArray(32) { 2 }, ByteArray(32) { 3 })
        vault.savePairing(PairedMacSecret(brokerMacId, "Broker Mini", m2p = brokerKeys.m2p, p2m = brokerKeys.p2m, pairedAtMs = 1_000L))

        val engine = PhoneEngine(
            vault = vault,
            store = store,
            mqttFactory = { loopbackBroker.makeClient(it) },
            directDialer = RealDirectDialer(connectTimeoutMs = 2_000L),
            allowDirectLoopback = true,
        )
        val macMqtt = loopbackBroker.makeClient()
        try {
            macMqtt.connect(
                MqttConfig(
                    brokerCfg.host, brokerCfg.port, brokerCfg.wsPort, brokerCfg.username, brokerCfg.password,
                    "mac-$brokerMacId", insecureLocal = true,
                ),
            )
            val upTopic = topicUp(brokerCfg.username, brokerMacId)
            val downTopic = topicDown(brokerCfg.username, vault.phoneId)
            macMqtt.subscribe(upTopic)

            engine.start()
            engine.setForeground(true)
            engine.awaitState { it.connection is ConnectionState.Connected }

            // Bring Broker Mac online over MQTT.
            val brokerResponder = launch {
                macMqtt.events.collect { event ->
                    val msgEvent = event as? MqttEvent.Message ?: return@collect
                    if (msgEvent.topic != upTopic) return@collect
                    val frame = parseFrame(msgEvent.payload)
                    val msg = WireCodec.decode(openMessage(brokerKeys.p2m, upTopic, frame).head)
                    if (msg is Hello) {
                        val ack = HelloAck(msg.nonce, "ep-broker", "Broker Mini", directMac.caps, SlotInfo(true, false))
                        macMqtt.publish(downTopic, sealMessage(brokerKeys.m2p, downTopic, brokerMacId, KID_PAIR, WireCodec.plain(ack, System.currentTimeMillis())))
                        macMqtt.publish(downTopic, sealMessage(brokerKeys.m2p, downTopic, brokerMacId, KID_PAIR, WireCodec.plain(InboxSnapshot("ep-broker", 1u, emptyList()), System.currentTimeMillis())))
                    }
                }
            }
            macMqtt.publish(
                topicPresence(brokerCfg.username, brokerMacId),
                WireCodec.json.encodeToString(Presence(1, System.currentTimeMillis() / 1000, "mac", e = "ep-broker")).encodeToByteArray(),
                retain = true,
            )
            engine.awaitState { it.macs[brokerMacId]?.online == true }

            // Pair Direct Mac while Broker Mac is online — both coexist!
            val directJob = directMac.acceptAndPair(this)
            engine.startPairing(directMac.pairCode())
            val bothOnline = engine.awaitState {
                it.macs[brokerMacId]?.online == true && it.macs[directMac.macId]?.online == true
            }
            assertFalse(bothOnline.macs.getValue(brokerMacId).isDirect)
            assertTrue(bothOnline.macs.getValue(directMac.macId).isDirect)

            // Unpairing the Broker Mac clears vault.broker while keeping the Direct Mac online!
            engine.unpairMac(brokerMacId)
            val directOnly = engine.awaitState {
                brokerMacId !in it.macs && it.macs[directMac.macId]?.online == true &&
                    it.connection == ConnectionState.Connected(MqttTransportVia.DIRECT)
            }
            assertNull(vault.broker)
            assertEquals(1, directOnly.macs.size)

            brokerResponder.cancel()
            directJob.cancel()
        } finally {
            macMqtt.disconnect()
            engine.shutdown()
            directMac.close()
        }
    }

    @Test
    fun brokerModeAutoAcceleratesOverLanDirectAndRecoversToBrokerOnDrop() = runBlocking {
        val brokerMacId = randomDeviceId()
        val loopbackBroker = LoopbackMqttBroker()
        val vault = InMemoryVault()
        val store = InMemoryLocalStore()
        val brokerCfg = BrokerConfig("127.0.0.1", 1883, 0, "accel", "secret", "https://relay.example.com/askhuman", insecureLocal = true)
        vault.saveBroker(brokerCfg)
        val keys = PairKeys(ByteArray(32) { 3 }, ByteArray(32) { 4 }, ByteArray(32) { 5 })
        vault.savePairing(PairedMacSecret(brokerMacId, "Broker LAN Mac", m2p = keys.m2p, p2m = keys.p2m, pairedAtMs = 1_000L))
        val caps = Caps(
            newTask = true, interject = true, watch = true,
            bgMqttPush = true, pushProbe = true, unifiedPush = true,
            trafficUsage = true, binary = true, localTransfer = true,
        )

        val engine = PhoneEngine(
            vault = vault,
            store = store,
            mqttFactory = { loopbackBroker.makeClient(it) },
            directDialer = RealDirectDialer(connectTimeoutMs = 2_000L),
            allowDirectLoopback = true,
            autoDirectAcceleration = true,
        )
        val macMqtt = loopbackBroker.makeClient()
        val accelServer = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
        val directInbox = Channel<WireMessage>(Channel.UNLIMITED)
        val mqttInbox = Channel<WireMessage>(Channel.UNLIMITED)
        var accelPeerSocket: Socket? = null
        var accelOut: DataOutputStream? = null

        try {
            macMqtt.connect(
                MqttConfig(
                    brokerCfg.host, brokerCfg.port, brokerCfg.wsPort, brokerCfg.username, brokerCfg.password,
                    "mac-$brokerMacId", insecureLocal = true,
                ),
            )
            val upTopic = topicUp(brokerCfg.username, brokerMacId)
            val downTopic = topicDown(brokerCfg.username, vault.phoneId)
            macMqtt.subscribe(upTopic)

            val brokerResponder = launch(Dispatchers.IO) {
                macMqtt.events.collect { event ->
                    val msgEvent = event as? MqttEvent.Message ?: return@collect
                    if (msgEvent.topic != upTopic) return@collect
                    val msg = WireCodec.decode(openMessage(keys.p2m, upTopic, parseFrame(msgEvent.payload)).head)
                    mqttInbox.trySend(msg)
                    when (msg) {
                        is Hello -> {
                            val ack = HelloAck(msg.nonce, "ep-accel", "Broker LAN Mac", caps, SlotInfo(true, false))
                            macMqtt.publish(downTopic, sealMessage(keys.m2p, downTopic, brokerMacId, KID_PAIR, WireCodec.plain(ack, System.currentTimeMillis())))
                            macMqtt.publish(downTopic, sealMessage(keys.m2p, downTopic, brokerMacId, KID_PAIR, WireCodec.plain(InboxSnapshot("ep-accel", 1u, emptyList()), System.currentTimeMillis())))
                        }
                        is DirectRequest -> if (!msg.close) {
                            val secret = ByteArray(32) { (it + 21).toByte() }
                            val offer = DirectOffer(msg.id, listOf("127.0.0.1"), accelServer.localPort, encodeBase64Url(secret))
                            launch(Dispatchers.IO) {
                                val peer = accelServer.accept()
                                accelPeerSocket = peer
                                val input = DataInputStream(peer.getInputStream())
                                val output = DataOutputStream(peer.getOutputStream())
                                accelOut = output
                                val clientTag = ByteArray(TAG_BYTES)
                                input.readFully(clientTag)
                                val aad = msg.id.encodeToByteArray()
                                aeadOpen(secret, ByteArray(NONCE_BYTES) { 0 }, aad, clientTag)
                                output.write(aeadSeal(secret, ByteArray(NONCE_BYTES) { 1 }, aad, ByteArray(0)))
                                output.flush()
                                try {
                                    while (true) {
                                        val len = input.readInt()
                                        if (len == 0) continue
                                        val buf = ByteArray(len)
                                        input.readFully(buf)
                                        val frame = parseFrame(buf)
                                        val directMsg = WireCodec.decode(openMessage(keys.p2m, upTopic, frame).head)
                                        directInbox.trySend(directMsg)
                                        if (directMsg is AnswerSubmit) {
                                            val ackBytes = sealMessage(keys.m2p, downTopic, brokerMacId, KID_PAIR, WireCodec.plain(AnswerAck(directMsg.clientMsgId, directMsg.requestId, "accepted"), System.currentTimeMillis()))
                                            output.writeInt(ackBytes.size)
                                            output.write(ackBytes)
                                            output.flush()
                                        }
                                    }
                                } catch (_: IOException) {
                                    // Closed intentionally during drop recovery test.
                                }
                            }
                            macMqtt.publish(downTopic, sealMessage(keys.m2p, downTopic, brokerMacId, KID_PAIR, WireCodec.plain(offer, System.currentTimeMillis())))
                        }
                        else -> Unit
                    }
                }
            }

            engine.start()
            engine.setForeground(true)
            engine.awaitState { it.connection is ConnectionState.Connected }
            macMqtt.publish(
                topicPresence(brokerCfg.username, brokerMacId),
                WireCodec.json.encodeToString(Presence(1, System.currentTimeMillis() / 1000, "mac", e = "ep-accel")).encodeToByteArray(),
                retain = true,
            )

            // Wait for automatic Broker-mode LAN direct acceleration to come up!
            val accelerated = engine.awaitState {
                val m = it.macs[brokerMacId]
                m != null && m.online && m.fullSynced && m.directAccelerated
            }
            assertFalse(accelerated.macs.getValue(brokerMacId).isDirect)
            assertTrue(accelerated.macs.getValue(brokerMacId).directAccelerated)
            assertEquals("127.0.0.1:${accelServer.localPort}", accelerated.macs.getValue(brokerMacId).directAddress)

            // Deliver a request over the direct TCP link and verify AnswerSubmit goes via Direct TCP!
            val reqView = RequestView(
                id = "req-accel",
                kind = "ask",
                createdAt = System.currentTimeMillis(),
                agent = AgentRef("codex", "Agent"),
                project = ProjectRef("p1", "Proj"),
                source = "cli",
                contentHash = "hash-accel",
                ask = AskView(false, MessageView("LAN fast?", emptyList()), emptyList(), selectOnly = false, single = true),
            )
            val reqBytes = sealMessage(keys.m2p, downTopic, brokerMacId, KID_PAIR, WireCodec.plain(RequestNew(2u, reqView, full = true), System.currentTimeMillis()))
            accelOut!!.writeInt(reqBytes.size)
            accelOut!!.write(reqBytes)
            accelOut!!.flush()
            engine.awaitState { it.inbox.any { item -> item.requestId == "req-accel" } }

            engine.submitAnswer(brokerMacId, "req-accel", listOf(AnswerItem(q = 0, text = "Fast!")))
            val gotDirectAnswer = withTimeout(3_000L) {
                var found: AnswerSubmit? = null
                while (found == null) {
                    val m = directInbox.receive()
                    if (m is AnswerSubmit) found = m
                }
                found
            }
            assertEquals("req-accel", gotDirectAnswer.requestId)
            engine.awaitState { it.outbox.isEmpty() }

            // Drop the direct TCP socket abruptly: Mac stays online via Broker, sends DirectRequest(close=true) + Resync!
            accelPeerSocket!!.close()
            engine.awaitState {
                val m = it.macs[brokerMacId]
                m != null && m.online && !m.directAccelerated && m.directAddress == null
            }
            var sawCloseBarrier = false
            var sawInboxResync = false
            withTimeout(3_000L) {
                while (!sawCloseBarrier || !sawInboxResync) {
                    val m = mqttInbox.receive()
                    if (m is DirectRequest && m.close) sawCloseBarrier = true
                    if (m is Resync && m.stream == "inbox") sawInboxResync = true
                }
            }
            assertTrue(sawCloseBarrier && sawInboxResync)

            brokerResponder.cancel()
        } finally {
            runCatching { accelPeerSocket?.close() }
            runCatching { accelServer.close() }
            macMqtt.disconnect()
            engine.shutdown()
        }
    }
}
