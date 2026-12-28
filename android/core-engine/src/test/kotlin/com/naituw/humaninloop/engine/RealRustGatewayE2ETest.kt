package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.*
import com.naituw.humaninloop.transport.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.filterIsInstance
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.serialization.json.*
import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Assumptions
import org.junit.jupiter.api.Test
import java.io.File
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.nio.file.Files
import java.util.Base64
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit.SECONDS

private const val HOST = "127.0.0.1"
private const val USERNAME = "e2euser"
private const val PASSWORD = "e2esecret"

class RealRustGatewayE2ETest {
    private val binaryPath = System.getProperty("askhuman.e2e.binary", "")
    private lateinit var root: File
    private val home get() = root.resolve("home")

    @Test
    fun pairAnswerAndWithdrawBackgroundNotification() = runBlocking {
        Assumptions.assumeTrue(binaryPath.isNotBlank() && File(binaryPath).canExecute())
        val broker = File(System.getProperty("askhuman.repo.root"), "ios/Tools/local-broker/broker.js")
        root = Files.createTempDirectory("ah-").toFile()
        try {
            child("node", broker.absolutePath, "--port", "0", "--host", HOST, "--user", "$USERNAME:$PASSWORD") {
                val line = CompletableFuture.supplyAsync { it.inputReader().readLine() }.get(15, SECONDS)
                check(line != null && line.startsWith("READY ")) { "Local MQTT broker did not start" }
                val ready = Json.parseToJsonElement(line.removePrefix("READY ")).jsonObject
                val port = ready.getValue("port").jsonPrimitive.int
                configure(port)
                try {
                    awaitStatus("Rust broker connection") { it["connected"] == JsonPrimitive(true) }
                    exercisePhone(port)
                } finally {
                    cli("daemon", "stop", "--force")
                }
            }
        } finally {
            root.deleteRecursively()
        }
    }

    @Test
    fun directModePairAnswerBackgroundPushAndWithdrawalWithoutBroker(): Unit = runBlocking {
        Assumptions.assumeTrue(binaryPath.isNotBlank() && File(binaryPath).canExecute())
        root = Files.createTempDirectory("ah-direct-").toFile()
        try {
            configureDirect()
            try {
                awaitStatus("Rust direct listener") {
                    it["connected"] == JsonPrimitive(true) && it["via"] == JsonPrimitive("direct")
                }
                exerciseDirectPhone()
            } finally {
                cli("daemon", "stop", "--force")
            }
        } finally {
            root.deleteRecursively()
        }
    }

    private fun configureDirect() {
        home.mkdir()
        home.resolve("config.json").writeText(
            """
            {
              "general": {"language": "en", "menuBarIcon": "off"},
              "channels": {
                "popup": {"enabled": false},
                "ios": {
                  "enabled": true,
                  "mode": "direct",
                  "directPort": 0,
                  "directFixedHost": "$HOST",
                  "macName": "Direct E2E Mac",
                  "relayUrl": "http://$HOST:9",
                  "alertAfterSecs": 0
                }
              }
            }
            """.trimIndent(),
        )
        cli("daemon", "start")
    }

    private suspend fun exerciseDirectPhone(): Unit = coroutineScope {
        val vault = InMemoryVault()
        val store = InMemoryLocalStore().apply { preferences = UserPreferences(deliveryMode = DeliveryMode.BG_MQTT) }
        val engine = PhoneEngine(
            vault = vault,
            store = store,
            mqttFactory = { error("MQTT broker must not be instantiated in Direct mode") },
            directDialer = RealDirectDialer(connectTimeoutMs = 3_000L),
            allowDirectLoopback = true,
        )
        try {
            engine.start()
            engine.setForeground(true)
            val macId = pair(engine)
            assertNull(vault.broker)
            assertTrue(engine.state.value.macs.getValue(macId).isDirect)
            assertEquals(ConnectionState.Connected(MqttTransportVia.DIRECT), engine.state.value.connection)
            awaitDirectPresence(vault.phoneId, foreground = true)
            answerQuestion(engine, macId)

            engine.setDeliveryMode(DeliveryMode.BG_MQTT)
            engine.setForeground(false)
            awaitDirectPresence(vault.phoneId, foreground = false)
            assertTrue(engine.probeConnection(timeoutMs = 5_000L, minIdleMs = 0L))

            val received = async(start = CoroutineStart.UNDISPATCHED) {
                engine.events.filterIsInstance<EngineEvent.NotificationReceived>().first()
            }
            askHuman("Direct background ping?") { ask ->
                val notification = await("direct background notification") { received.await() }
                assertEquals(macId, notification.macId)
                assertEquals("ask", notification.payload.k)
                assertEquals("Direct background ping?", notification.payload.text)
                val requestId = checkNotNull(notification.payload.rid)

                val cancelled = async(start = CoroutineStart.UNDISPATCHED) {
                    engine.events.filterIsInstance<EngineEvent.NotificationCancelled>().first()
                }
                assertTrue(ask.isAlive)
                ask.terminate()
                assertEquals(EngineEvent.NotificationCancelled(macId, requestId), await("direct withdrawal") { cancelled.await() })
            }

            engine.setForeground(true)
            awaitDirectPresence(vault.phoneId, foreground = true)
            await("foreground resync after direct background") {
                engine.state.first { it.macs[macId]?.fullSynced == true && it.macs[macId]?.syncDeferred == false }
            }
        } finally {
            engine.shutdown()
        }
    }

    private suspend fun awaitDirectPresence(phoneId: String, foreground: Boolean) {
        awaitStatus("Rust direct phone state foreground=$foreground") { status ->
            val phone = status["phones"]?.jsonArray?.singleOrNull()?.jsonObject ?: return@awaitStatus false
            phone["phoneId"] == JsonPrimitive(phoneId) && phone["online"] == JsonPrimitive(true) &&
                phone["direct"] == JsonPrimitive(true) && phone["foreground"] == JsonPrimitive(foreground) &&
                phone["pushTransport"] == JsonPrimitive("bg_mqtt")
        }
    }

    private fun configure(port: Int) {
        // These local settings have no channel set flags. Seed them before the daemon starts.
        home.mkdir()
        home.resolve("config.json").writeText(
            """
            {
              "general": {"language": "en", "menuBarIcon": "off"},
              "channels": {
                "popup": {"enabled": false},
                "ios": {"insecureLocal": true, "alertAfterSecs": 0}
              }
            }
            """.trimIndent(),
        )
        cli(
            "channel", "set", "ios", "--enable", "--host", HOST, "--port", port.toString(), "--ws-port", "0",
            "--username", USERNAME, "--password-stdin", "--relay-url", "http://$HOST:9", "--mac-name", "E2E Mac",
            stdin = PASSWORD,
        )
        cli("daemon", "start")
    }

    private suspend fun exercisePhone(port: Int) {
        val vault = InMemoryVault()
        val store = InMemoryLocalStore().apply { preferences = UserPreferences(deliveryMode = DeliveryMode.BG_MQTT) }
        val engine = PhoneEngine(vault, store, mqttFactory = { traffic ->
            // Pair codes do not carry the local plaintext opt-in.
            val client = RealMqttClient(traffic)
            object : MqttClient by client {
                override suspend fun connect(config: MqttConfig) = client.connect(config.copy(insecureLocal = true))
            }
        })
        try {
            engine.start()
            engine.setForeground(true)
            val macId = pair(engine)
            awaitPresence(vault.phoneId, foreground = true)
            answerQuestion(engine, macId)

            engine.setDeliveryMode(DeliveryMode.BG_MQTT)
            engine.setForeground(false)
            awaitPresence(vault.phoneId, foreground = false)
            checkBackgroundPush(engine, macId, port)
        } finally {
            engine.shutdown()
        }
    }

    @Test
    fun brokerModeAutoAcceleratesOverLanDirectAndFallsBackCleanly(): Unit = runBlocking {
        Assumptions.assumeTrue(binaryPath.isNotBlank() && File(binaryPath).canExecute())
        val broker = File(System.getProperty("askhuman.repo.root"), "ios/Tools/local-broker/broker.js")
        root = Files.createTempDirectory("ah-accel-").toFile()
        try {
            child("node", broker.absolutePath, "--port", "0", "--host", HOST, "--user", "$USERNAME:$PASSWORD") {
                val line = CompletableFuture.supplyAsync { it.inputReader().readLine() }.get(15, SECONDS)
                check(line != null && line.startsWith("READY ")) { "Local MQTT broker did not start" }
                val ready = Json.parseToJsonElement(line.removePrefix("READY ")).jsonObject
                val port = ready.getValue("port").jsonPrimitive.int
                configure(port)
                try {
                    awaitStatus("Rust broker connection") { it["connected"] == JsonPrimitive(true) }
                    exerciseBrokerLanAcceleration()
                } finally {
                    cli("daemon", "stop", "--force")
                }
            }
        } finally {
            root.deleteRecursively()
        }
    }

    private suspend fun exerciseBrokerLanAcceleration(): Unit = coroutineScope {
        val vault = InMemoryVault()
        val store = InMemoryLocalStore().apply { preferences = UserPreferences(deliveryMode = DeliveryMode.BG_MQTT) }
        val engine = PhoneEngine(
            vault = vault,
            store = store,
            mqttFactory = { traffic ->
                val client = RealMqttClient(traffic)
                object : MqttClient by client {
                    override suspend fun connect(config: MqttConfig) = client.connect(config.copy(insecureLocal = true))
                }
            },
            directDialer = RealDirectDialer(connectTimeoutMs = 3_000L),
            allowDirectLoopback = true,
            autoDirectAcceleration = true,
        )
        try {
            engine.start()
            engine.setForeground(true)
            val macId = pair(engine)
            awaitPresence(vault.phoneId, foreground = true)

            // Wait for automatic Broker-mode LAN direct acceleration on both Android and Rust sides.
            val accelerated = await("LAN direct acceleration") {
                engine.state.first { it.macs[macId]?.directAccelerated == true }
            }
            assertTrue(accelerated.macs.getValue(macId).caps.localTransfer)
            awaitStatus("Rust to report phone.direct=true") { status ->
                val phone = status["phones"]?.jsonArray?.singleOrNull()?.jsonObject ?: return@awaitStatus false
                phone["phoneId"] == JsonPrimitive(vault.phoneId) && phone["direct"] == JsonPrimitive(true)
            }

            // Answer a real question while accelerated over LAN direct TCP — zero broker traffic for request/answer.
            answerQuestion(engine, macId)
            val afterDirectAnswer = Json.parseToJsonElement(cli("channel", "ios", "status", "--json")).jsonObject
            val byType = afterDirectAnswer["traffic"]?.jsonObject?.get("byType")?.jsonObject
            assertTrue(byType?.containsKey("out:request.deliver") != true, "request.deliver should bypass broker when direct-accelerated: $byType")
            assertTrue(byType?.containsKey("in:answer.submit") != true, "answer.submit should bypass broker when direct-accelerated: $byType")

            // Going to background cleanly tears down the LAN direct link while keeping BG MQTT alive.
            engine.setDeliveryMode(DeliveryMode.BG_MQTT)
            engine.setForeground(false)
            await("direct acceleration cleared on background") {
                engine.state.first { it.macs[macId]?.directAccelerated == false }
            }
            awaitStatus("Rust to report phone.direct=false in background") { status ->
                val phone = status["phones"]?.jsonArray?.singleOrNull()?.jsonObject ?: return@awaitStatus false
                phone["phoneId"] == JsonPrimitive(vault.phoneId) &&
                    phone["foreground"] == JsonPrimitive(false) &&
                    (phone["direct"] == null || phone["direct"] == JsonPrimitive(false))
            }

            // Returning to foreground automatically re-establishes LAN direct acceleration.
            engine.setForeground(true)
            await("LAN direct acceleration restored on foreground") {
                engine.state.first { it.macs[macId]?.directAccelerated == true }
            }
            awaitStatus("Rust to report phone.direct=true again on foreground") { status ->
                val phone = status["phones"]?.jsonArray?.singleOrNull()?.jsonObject ?: return@awaitStatus false
                phone["phoneId"] == JsonPrimitive(vault.phoneId) &&
                    phone["foreground"] == JsonPrimitive(true) &&
                    phone["direct"] == JsonPrimitive(true)
            }
        } finally {
            engine.shutdown()
        }
    }

    @Test
    fun localPreviewTunnelServesRealLoopbackHttpOverDirectAndBroker(): Unit = runBlocking {
        Assumptions.assumeTrue(binaryPath.isNotBlank() && File(binaryPath).canExecute())
        val broker = File(System.getProperty("askhuman.repo.root"), "ios/Tools/local-broker/broker.js")
        root = Files.createTempDirectory("ah-preview-").toFile()
        val devServer = ServerSocket(0, 16, InetAddress.getByName(HOST))
        val devPort = devServer.localPort
        val serverJob = launch(Dispatchers.IO) {
            try {
                while (isActive) {
                    val client = devServer.accept()
                    launch(Dispatchers.IO) {
                        client.use { s ->
                            val reqBytes = ByteArray(4096)
                            val n = s.getInputStream().read(reqBytes)
                            val reqText = if (n > 0) reqBytes.copyOf(n).decodeToString() else ""
                            val body = "hello-from-mac-loopback:${reqText.lineSequence().firstOrNull().orEmpty()}"
                            val response = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: ${body.length}\r\nConnection: close\r\n\r\n$body"
                            s.getOutputStream().write(response.encodeToByteArray())
                            s.getOutputStream().flush()
                        }
                    }
                }
            } catch (_: Exception) {
                // Server closed on teardown.
            }
        }
        try {
            child("node", broker.absolutePath, "--port", "0", "--host", HOST, "--user", "$USERNAME:$PASSWORD") {
                val line = CompletableFuture.supplyAsync { it.inputReader().readLine() }.get(15, SECONDS)
                check(line != null && line.startsWith("READY ")) { "Local MQTT broker did not start" }
                val ready = Json.parseToJsonElement(line.removePrefix("READY ")).jsonObject
                val port = ready.getValue("port").jsonPrimitive.int
                configure(port)
                try {
                    awaitStatus("Rust broker connection") { it["connected"] == JsonPrimitive(true) }
                    exerciseLocalPreview(devPort)
                } finally {
                    cli("daemon", "stop", "--force")
                }
            }
        } finally {
            runCatching { devServer.close() }
            serverJob.cancel()
            root.deleteRecursively()
        }
    }

    private suspend fun exerciseLocalPreview(devPort: Int): Unit = coroutineScope {
        val vault = InMemoryVault()
        val store = InMemoryLocalStore()
        val engine = PhoneEngine(
            vault = vault,
            store = store,
            mqttFactory = { traffic ->
                val client = RealMqttClient(traffic)
                object : MqttClient by client {
                    override suspend fun connect(config: MqttConfig) = client.connect(config.copy(insecureLocal = true))
                }
            },
            directDialer = RealDirectDialer(connectTimeoutMs = 3_000L),
            allowDirectLoopback = true,
            autoDirectAcceleration = true,
        )
        try {
            engine.start()
            engine.setForeground(true)
            val macId = pair(engine)
            awaitPresence(vault.phoneId, foreground = true)

            // 1. Direct LAN tunnel (broker = false)
            val (directResponse, directUsage) = runRealPreviewRequest(engine, macId, devPort, useBroker = false)
            assertTrue(directResponse.contains("200 OK"), directResponse)
            assertTrue(directResponse.contains("hello-from-mac-loopback:GET /direct-ping HTTP/1.1"), directResponse)
            assertEquals(0L, directUsage)

            // 2. Broker fallback tunnel (broker = true)
            val (brokerResponse, brokerUsage) = runRealPreviewRequest(engine, macId, devPort, useBroker = true)
            assertTrue(brokerResponse.contains("200 OK"), brokerResponse)
            assertTrue(brokerResponse.contains("hello-from-mac-loopback:GET /broker-ping HTTP/1.1"), brokerResponse)
            assertTrue(brokerUsage > 0L, "Expected positive broker usage estimate, got $brokerUsage")
        } finally {
            engine.shutdown()
        }
    }

    private suspend fun runRealPreviewRequest(
        engine: PhoneEngine,
        macId: String,
        devPort: Int,
        useBroker: Boolean,
    ): Pair<String, Long> = coroutineScope {
        val channel = engine.openLocalPreview(macId, broker = useBroker)
        val ready = CompletableDeferred<Unit>()
        var usageBytes = 0L
        val proxy = LocalWebProxy(channel, authorize = { it == devPort })
        val proxyPort = proxy.start()
        val pump = launch(Dispatchers.IO) {
            for (event in channel.events) {
                when (event) {
                    LocalPreviewChannel.Event.Ready -> ready.complete(Unit)
                    is LocalPreviewChannel.Event.Data -> proxy.receive(event.bytes)
                    is LocalPreviewChannel.Event.Usage -> usageBytes = event.bytes
                }
            }
            ready.completeExceptionally(AssertionError("Preview channel closed before ready"))
        }
        try {
            await("preview.ready (broker=$useBroker)") { ready.await() }
            val path = if (useBroker) "/broker-ping" else "/direct-ping"
            val auth = "Basic " + Base64.getEncoder().encodeToString("AskHuman:${proxy.password}".encodeToByteArray())
            val rawResponse = withContext(Dispatchers.IO) {
                Socket(HOST, proxyPort).use { s ->
                    s.soTimeout = 10_000
                    val req = buildString {
                        append("GET http://mac.localhost:$devPort$path HTTP/1.1\r\n")
                        append("Host: mac.localhost:$devPort\r\n")
                        append("Proxy-Authorization: $auth\r\n")
                        append("Proxy-Connection: keep-alive\r\n\r\n")
                    }
                    s.getOutputStream().write(req.encodeToByteArray())
                    s.getOutputStream().flush()
                    s.getInputStream().readBytes().decodeToString()
                }
            }
            rawResponse to usageBytes
        } finally {
            pump.cancel()
            proxy.stop()
            channel.close()
        }
    }

    @Test
    fun htmlDeltaDownloadReusesUnchangedBlocksOverRealRustGateway(): Unit = runBlocking {
        Assumptions.assumeTrue(binaryPath.isNotBlank() && File(binaryPath).canExecute())
        val broker = File(System.getProperty("askhuman.repo.root"), "ios/Tools/local-broker/broker.js")
        root = Files.createTempDirectory("ah-html-").toFile()
        try {
            child("node", broker.absolutePath, "--port", "0", "--host", HOST, "--user", "$USERNAME:$PASSWORD") {
                val line = CompletableFuture.supplyAsync { it.inputReader().readLine() }.get(15, SECONDS)
                check(line != null && line.startsWith("READY ")) { "Local MQTT broker did not start" }
                val ready = Json.parseToJsonElement(line.removePrefix("READY ")).jsonObject
                val port = ready.getValue("port").jsonPrimitive.int
                configure(port)
                try {
                    awaitStatus("Rust broker connection") { it["connected"] == JsonPrimitive(true) }
                    exerciseHtmlDeltaDownload()
                } finally {
                    cli("daemon", "stop", "--force")
                }
            }
        } finally {
            root.deleteRecursively()
        }
    }

    private suspend fun exerciseHtmlDeltaDownload(): Unit = coroutineScope {
        val vault = InMemoryVault()
        val store = InMemoryLocalStore()
        val engine = PhoneEngine(
            vault = vault,
            store = store,
            mqttFactory = { traffic ->
                val client = RealMqttClient(traffic)
                object : MqttClient by client {
                    override suspend fun connect(config: MqttConfig) = client.connect(config.copy(insecureLocal = true))
                }
            },
            autoDirectAcceleration = false,
        )
        try {
            engine.start()
            engine.setForeground(true)
            val macId = pair(engine)
            awaitPresence(vault.phoneId, foreground = true)

            // Build two >240 KB HTML documents with high-entropy pseudo-random paragraphs so DEFLATE
            // still leaves distinct blocks and v2 reuses ~95% of v1's content-defined blocks.
            val rng = java.util.Random(42L)
            val sharedBody = buildString(250_000) {
                append("<!doctype html><html><body>")
                repeat(2400) { idx ->
                    append("<section id=\"s").append(idx).append("\">")
                    repeat(80) { append(('a'.code + rng.nextInt(26)).toChar()) }
                    append("</section>\n")
                }
            }
            val v1Bytes = "$sharedBody<footer>version-one</footer></body></html>".encodeToByteArray()
            val v2Bytes = "$sharedBody<footer>version-two-edited</footer></body></html>".encodeToByteArray()
            assertTrue(v1Bytes.size > ASSET_CHUNK_BYTES)
            val v1File = root.resolve("report-v1.html").apply { writeBytes(v1Bytes) }
            val v2File = root.resolve("report-v2.html").apply { writeBytes(v2Bytes) }

            fun brokerBytesOut(): Long {
                val status = Json.parseToJsonElement(cli("channel", "ios", "status", "--json")).jsonObject
                return status["traffic"]?.jsonObject?.get("bytesOut")?.jsonPrimitive?.long ?: 0L
            }

            // 1. Download v1 over Broker via asset.html.get / asset.html.chunk
            val bytesBeforeV1 = brokerBytesOut()
            askHuman("Review v1 HTML", "-f", v1File.absolutePath, "-o!", "OK") { ask ->
                val item = await("v1 request") {
                    engine.state.first { it.inbox.singleOrNull()?.view?.ask != null }.inbox.single()
                }
                val asset = item.view!!.ask!!.message.files.single()
                assertEquals("text/html", asset.mime)
                val downloaded = engine.fetchAsset(macId, asset.assetId)
                assertArrayEquals(v1Bytes, downloaded)
                assertEquals(1, store.htmlBlockMaps(macId).size, "Expected HTML block map cached for v1")
                engine.openRequest(macId, item.requestId)
                engine.submitAnswer(macId, item.requestId, listOf(AnswerItem(q = 0, sel = listOf(0))))
                ask.successOutput("v1 answer")
                await("v1 cleared") { engine.state.first { it.inbox.isEmpty() } }
            }
            val bytesAfterV1 = brokerBytesOut()
            val deltaV1 = bytesAfterV1 - bytesBeforeV1
            assertTrue(deltaV1 > 80_000L, "Expected v1 transfer > 80 KB over broker, got $deltaV1")

            // 2. Download v2 — should reuse ~95% of cached blocks and transfer far fewer bytes!
            askHuman("Review v2 HTML", "-f", v2File.absolutePath, "-o!", "OK") { ask ->
                val item = await("v2 request") {
                    engine.state.first { it.inbox.singleOrNull()?.view?.ask != null }.inbox.single()
                }
                val asset = item.view!!.ask!!.message.files.single()
                val downloaded = engine.fetchAsset(macId, asset.assetId)
                assertArrayEquals(v2Bytes, downloaded)
                assertEquals(2, store.htmlBlockMaps(macId).size, "Expected HTML block map cached for v2")
                engine.openRequest(macId, item.requestId)
                engine.submitAnswer(macId, item.requestId, listOf(AnswerItem(q = 0, sel = listOf(0))))
                ask.successOutput("v2 answer")
                await("v2 cleared") { engine.state.first { it.inbox.isEmpty() } }
            }
            val deltaV2 = brokerBytesOut() - bytesAfterV1
            assertTrue(
                deltaV2 in 1L..(deltaV1 / 2),
                "Expected v2 delta ($deltaV2 B) to be less than half of v1 ($deltaV1 B)",
            )
        } finally {
            engine.shutdown()
        }
    }

    private suspend fun pair(engine: PhoneEngine): String {
        val pairCode = cli("channel", "ios", "pair", "--no-wait")
        assertTrue(pairCode.startsWith(PairCode.PREFIX))
        val sas = await("phone SAS") {
            // Capture SAS synchronously before pair.pending advances the StateFlow to CONFIRMING.
            val showing = async(Dispatchers.Unconfined) {
                engine.state.first { it.pairing?.stage == PairingStage.SAS }.pairing!!
            }
            engine.startPairing(pairCode)
            showing.await()
        }
        assertTrue(sas.sasCode.orEmpty().matches(Regex("[0-9]{6}")))
        val status = awaitStatus("Rust pairing approval") {
            it["pairing"]?.jsonObject?.get("stage") == JsonPrimitive("pending")
        }
        assertEquals(sas.sasCode, status.getValue("pairing").jsonObject.getValue("sas").jsonPrimitive.content)
        cli("channel", "ios", "allow")

        val macId = checkNotNull(sas.macId)
        val synced = await("pairing and initial inbox sync") {
            engine.state.first {
                val mac = it.macs[macId]
                it.pairing?.stage == PairingStage.DONE && mac?.online == true && mac.fullSynced
            }
        }
        val caps = synced.macs.getValue(macId).caps
        assertTrue(caps.bgMqttPush)
        assertTrue(caps.pushProbe)
        return macId
    }

    private suspend fun awaitPresence(phoneId: String, foreground: Boolean) {
        // setForeground enqueues the retained presence. Wait until Rust has applied it before asking.
        awaitStatus("Rust to see the phone online with foreground=$foreground") { status ->
            val phone = status["phones"]?.jsonArray?.singleOrNull()?.jsonObject ?: return@awaitStatus false
            phone["phoneId"] == JsonPrimitive(phoneId) && phone["online"] == JsonPrimitive(true) &&
                phone["foreground"] == JsonPrimitive(foreground) && phone["pushTransport"] == JsonPrimitive("bg_mqtt")
        }
    }

    private suspend fun answerQuestion(engine: PhoneEngine, macId: String) {
        askHuman("Choose deploy target", "-o!", "Staging", "-o", "Production") { ask ->
            val item = await("decrypted question") {
                engine.state.first { it.inbox.singleOrNull()?.view?.ask != null }.inbox.single()
            }
            assertEquals(macId, item.macId)
            val question = item.view!!.ask!!.questions.single()
            assertEquals("Choose deploy target", question.text)
            assertEquals(listOf("Staging", "Production"), question.options.map { it.text })
            assertTrue(question.options.first().recommended)
            engine.openRequest(macId, item.requestId)
            engine.submitAnswer(macId, item.requestId, listOf(AnswerItem(q = 0, sel = listOf(0))))
            val stdout = ask.successOutput("foreground question")
            assertTrue(stdout.lines().windowed(2).contains(listOf("[selected_options]", "Staging")), stdout)
            await("answered request to leave the inbox") { engine.state.first { it.inbox.isEmpty() } }
        }
    }

    private suspend fun checkBackgroundPush(engine: PhoneEngine, macId: String, port: Int) = coroutineScope {
        // Observe both directions at the broker. An MQTT PUBACK alone cannot prove a push.ack.
        val observer = RealMqttClient()
        try {
            observer.connect(MqttConfig(HOST, port, 0, USERNAME, PASSWORD, "e2e-observer", insecureLocal = true))
            val down = topicDown(USERNAME, engine.vault.phoneId)
            val up = topicUp(USERNAME, macId)
            assertTrue(observer.subscribe(listOf(down, up)))
            val keys = checkNotNull(engine.vault.pairing(macId))
            val messages = observer.events.filterIsInstance<MqttEvent.Message>().map {
                val key = if (it.topic == down) keys.m2p else keys.p2m
                WireCodec.decode(openMessage(key, it.topic, it.payload).head)
            }
            suspend fun acknowledgedPush(): PushDeliver {
                val push = await("push.deliver") { messages.filterIsInstance<PushDeliver>().first() }
                val ack = await("push.ack") { messages.filterIsInstance<PushAck>().first() }
                assertEquals(push.eventId, ack.eventId)
                return push
            }

            val received = async(start = CoroutineStart.UNDISPATCHED) {
                engine.events.filterIsInstance<EngineEvent.NotificationReceived>().first()
            }
            askHuman("Background ping?") { ask ->
                val alert = acknowledgedPush()
                val notification = await("notification") { received.await() }
                assertEquals(EngineEvent.NotificationReceived(macId, alert), notification)
                assertEquals("ask", notification.payload.k)
                assertEquals("Background ping?", notification.payload.text)
                val requestId = checkNotNull(notification.payload.rid)

                val cancelled = async(start = CoroutineStart.UNDISPATCHED) {
                    engine.events.filterIsInstance<EngineEvent.NotificationCancelled>().first()
                }
                assertTrue(ask.isAlive)
                ask.terminate()
                val resolved = acknowledgedPush()
                assertEquals("resolved", resolved.payload.k)
                assertEquals(requestId, resolved.payload.rid)
                assertEquals(alert.collapseId, resolved.collapseId)
                assertEquals(EngineEvent.NotificationCancelled(macId, requestId), await("withdrawal") { cancelled.await() })
            }
        } finally {
            observer.disconnect()
        }
    }

    private suspend fun <T : Any> await(what: String, block: suspend CoroutineScope.() -> T): T =
        withTimeoutOrNull(30_000, block) ?: throw AssertionError("Timed out waiting for $what")

    private suspend fun awaitStatus(what: String, ready: (JsonObject) -> Boolean): JsonObject {
        var last: JsonObject? = null
        return withTimeoutOrNull(30_000) {
            fun status() = Json.parseToJsonElement(cli("channel", "ios", "status", "--json")) as? JsonObject
            var current = status()
            last = current
            while (current == null || !ready(current)) {
                delay(200)
                current = status()
                last = current
            }
            current
        } ?: run {
            val logFile = home.resolve("daemon.log")
            val logTail = if (logFile.exists()) logFile.readLines().takeLast(30).joinToString("\n") else "<no daemon.log>"
            throw AssertionError("Timed out waiting for $what (last status=$last)\n--- daemon.log ---\n$logTail")
        }
    }

    private fun cli(vararg args: String, stdin: String = "") =
        askHuman(*args, stdin = stdin) { it.successOutput(args.joinToString(" ")) }

    private inline fun <T> askHuman(vararg args: String, stdin: String = "", block: (Process) -> T) = child(
        File(binaryPath).absolutePath, "--instance", "isolated", "--home", home.absolutePath, *args,
        stdin = stdin, block = block,
    )

    private inline fun <T> child(vararg args: String, stdin: String = "", block: (Process) -> T): T {
        val builder = ProcessBuilder(*args).directory(root).redirectError(ProcessBuilder.Redirect.INHERIT)
        // Exclude ASKHUMAN_RESOLVED_TARGET_V1 and all agent session variables, including for Node.
        builder.environment().apply {
            keys.retainAll(setOf("PATH"))
            put("HOME", root.absolutePath)
            put("LANG", "en_US.UTF-8")
        }
        val process = builder.start()
        try {
            process.outputStream.use { it.write(stdin.toByteArray()) }
            return block(process)
        } finally {
            process.terminate()
        }
    }

    private fun Process.successOutput(command: String): String {
        val stdout = CompletableFuture.supplyAsync { inputReader().readText() }
        assertTrue(waitFor(30, SECONDS), "Timed out running $command")
        assertEquals(0, exitValue(), command)
        return stdout.get(5, SECONDS).trim()
    }

    private fun Process.terminate() {
        if (!isAlive) return
        destroy()
        if (!waitFor(5, SECONDS)) destroyForcibly().waitFor(5, SECONDS)
    }
}
