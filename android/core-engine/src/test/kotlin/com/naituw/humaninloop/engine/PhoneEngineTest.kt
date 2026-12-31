@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)

package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.*
import com.naituw.humaninloop.transport.*
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.filterNot
import kotlinx.coroutines.flow.filterIsInstance
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.jupiter.api.Assertions.*
import org.junit.jupiter.api.Test
import java.io.IOException

private const val NOW = 1_798_358_400_000L
private const val USER = "fixture"
private const val RELAY = "https://push.example.invalid"
private val CAPS = Caps(true, true, true, bgMqttPush = true, pushProbe = true, unifiedPush = true, todos = true,
    sessionMarks = true, sessionHistory = true, binary = true, assetPreview = true, batchNoteAck = true)

class PhoneEngineTest {
    private class Lab(val test: TestScope, mode: DeliveryMode = DeliveryMode.BG_MQTT) {
        val broker = LoopbackMqttBroker(mapOf(USER to "fixture"))
        val mac = broker.makeClient()
        val vault = InMemoryVault()
        val store = InMemoryLocalStore(nowMs = { NOW })
        val id = randomDeviceId()
        val down = topicDown(USER, vault.phoneId)
        val presence = topicPresence(USER, vault.phoneId)
        val messages = mutableListOf<MqttEvent.Message>()
        val events = mutableListOf<EngineEvent>()
        val clients = mutableListOf<LocalMqttClient>()
        val probes = mutableListOf<PushProbe>()
        init { store.preferences = UserPreferences(deliveryMode = mode) }

        fun engine(
            features: FeatureCapabilities = FeatureCapabilities.FULL,
            onNotificationEvent: ((EngineEvent) -> Boolean)? = events::add,
            local: LocalStore = store,
            clock: () -> Long = { NOW },
            onPushDisabled: suspend () -> Unit = {},
            onUnifiedPushDisabled: suspend () -> Unit = {},
            wrapClient: (MqttClient) -> MqttClient = { it },
        ) = PhoneEngine(
            vault, local, mqttFactory = { wrapClient(broker.makeClient(it).also(clients::add)) },
            dispatcher = StandardTestDispatcher(test.testScheduler), nowMs = clock, capabilities = features,
            onPushDisabled = onPushDisabled,
            onUnifiedPushDisabled = onUnifiedPushDisabled,
            onNotificationEvent = onNotificationEvent, onProbeStarted = { _, probe -> probes.add(probe) },
        )

        suspend fun setup(vararg ids: String) {
            mac.connect(MqttConfig("broker.invalid", 8883, 0, USER, "fixture", "mac"))
            mac.subscribe(listOf("ah/$USER/u/+", "ah/$USER/p/+", presence))
            test.backgroundScope.launch {
                mac.events.filterIsInstance<MqttEvent.Message>().collect { messages.add(it) }
            }
            if (ids.isNotEmpty()) vault.saveBroker(BrokerConfig("broker.invalid", 8883, 0, USER, "fixture", RELAY))
            for ((n, key) in ids.withIndex()) {
                vault.savePairing(PairedMacSecret(key, "Studio $n", m2p = ByteArray(32) { n.toByte() },
                    p2m = ByteArray(32) { (n + 5).toByte() }, pairedAtMs = NOW))
            }
        }

        fun drain() = test.runCurrent()
        fun retained() = broker.retainedPayload(presence)?.let { WireCodec.json.decodeFromString<Presence>(it.decodeToString()) }
        fun sent(macId: String = id): List<OpenedMessage> {
            drain()
            val key = vault.pairing(macId)!!.p2m
            return messages.filter { it.topic == topicUp(USER, macId) }.map { openMessage(key, it.topic, it.payload) }
        }
        inline fun <reified T> all(macId: String = id) = sent(macId).map { WireCodec.decode(it.head) }.filterIsInstance<T>()
        suspend fun receive(body: WireMessage, macId: String = id, ts: Long = NOW, mid: String = randomMsgId(), blob: ByteArray? = null) {
            val key = vault.pairing(macId)!!.m2p
            val payload = if (blob != null) sealBlob(key, down, macId, KID_PAIR, WireCodec.blobHeader(body, ts, mid), blob)
            else sealMessage(key, down, macId, KID_PAIR, WireCodec.plain(body, ts, mid))
            mac.publish(down, payload)
            drain()
        }
        suspend fun ack(macId: String = id, caps: Caps = CAPS, epoch: String = "epoch", ts: Long = NOW) {
            val hello = all<Hello>(macId).last()
            receive(HelloAck(hello.nonce, epoch, "Studio", caps, SlotInfo(true, true),
                syncDeferred = hello.deferSync && caps.bgMqttPush), macId, ts = ts)
        }
        suspend fun startForeground(engine: PhoneEngine) {
            engine.setForeground(true)
            engine.start()
            drain()
        }
        suspend fun inbox() {
            val project = ProjectRef("sample", "SampleApp")
            val agent = AgentRef("codex", "Codex")
            val view = RequestView("r", "ask", NOW, agent, project, "cli", "hash", agentKey = "codex:a",
                ask = AskView(true, MessageView("Review?", emptyList()), listOf(QuestionView("Ship?", emptyList())), false, true))
            val summary = RequestSummary("r", "ask", project, agent, NOW, "Review?", "hash", 1u)
            receive(InboxSnapshot("epoch", 3u, listOf(summary), listOf(view)))
        }

        suspend fun pairUntilAccept(engine: PhoneEngine): PairKeys {
            val key = X25519KeyPair()
            val secret = ByteArray(32) { it.toByte() }
            val ticket = randomTicketId()
            val code = PairCode(host = "broker.invalid", port = 8883, wsPort = 0, username = USER,
                password = "fixture", relayUrl = RELAY, macId = id, macName = "Studio", ticketId = ticket,
                ticketSecret = encodeBase64Url(secret), macPubKey = encodeBase64Url(key.publicKey), expiresAt = NOW / 1000 + 180)
            engine.startPairing(code.encode())
            drain()
            val topic = topicPair(USER, ticket)
            val tk = ticketKey(secret, ticket)
            val request = WireCodec.decode(openMessage(tk, topic, messages.single { it.topic == topic }.payload).head) as PairRequest
            assertEquals("android", request.platform)
            val phone = decodeBase64Url(request.ek)
            val keys = derivePairKeys(key.sharedSecret(phone), secret, id, request.phoneId, ticket, key.publicKey, phone)
            assertEquals(sasCode(keys.sas), engine.state.value.pairing?.sasCode)
            assertEquals(6, engine.state.value.pairing?.sasCode?.length)
            mac.publish(topic, sealMessage(tk, topic, id, KID_TICKET, WireCodec.plain(PairPending(id), NOW)))
            drain()
            assertEquals(PairingStage.CONFIRMING, engine.state.value.pairing?.stage)
            mac.publish(down, sealMessage(keys.m2p, down, id, KID_PAIR, WireCodec.plain(PairAccept(id, "Studio", CAPS), NOW)))
            drain()
            return keys
        }
    }

    @Test
    fun pairingDerivesTheSameSasAndKeepsFcmOutOfPairDone() = runTest {
        with(Lab(this, DeliveryMode.HYBRID)) {
            setup()
            val engine = engine()
            startForeground(engine)
            engine.registerPushHandle("fcm", "v2.demo", "prod", NOW / 1000 + 500, "digest", RELAY)
            val keys = pairUntilAccept(engine)
            assertEquals(PairingStage.DONE, engine.state.value.pairing?.stage)
            assertArrayEquals(keys.p2m, vault.pairing(id)?.p2m)
            assertEquals(PairDone("Android"), all<PairDone>().single())
            assertTrue(all<PushRegister>().isEmpty())
            ack(caps = CAPS.copy(pushProbe = false))
            assertTrue(all<PushRegister>().isEmpty())
            engine.shutdown()
        }
    }

    @Test
    fun unacknowledgedPairDoneNeverInstallsTheNewKeys() = runTest {
        with(Lab(this)) {
            setup()
            val result = CompletableDeferred<Boolean>()
            val engine = engine { client ->
                object : MqttClient by client {
                    override suspend fun publishAndAwaitAck(
                        topic: String, payload: ByteArray, retained: Boolean, priority: Boolean, timeoutMs: Long,
                    ): Boolean {
                        client.publish(topic, payload, retained, priority)
                        return result.await()
                    }
                }
            }
            startForeground(engine)
            val keys = pairUntilAccept(engine)
            val done = messages.single { it.topic == topicUp(USER, id) }
            assertTrue(WireCodec.decode(openMessage(keys.p2m, done.topic, done.payload).head) is PairDone)
            assertEquals(PairingStage.CONFIRMING, engine.state.value.pairing?.stage)
            assertNull(vault.pairing(id))
            result.complete(false)
            drain()
            assertEquals(PairingStage.FAILED, engine.state.value.pairing?.stage)
            assertNull(vault.broker)
            assertNull(vault.pairing(id))
            assertTrue(engine.state.value.macs.isEmpty())
            engine.shutdown()
        }
    }

    @Test
    fun connectAndSubscribeFailuresRetryWithBackoff() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine { client ->
                val attempt = clients.size
                object : MqttClient by client {
                    override suspend fun connect(config: MqttConfig) {
                        if (attempt == 1) throw IOException("No route")
                        client.connect(config)
                    }

                    override suspend fun subscribe(filters: List<String>): Boolean = when (attempt) {
                        2 -> throw IOException("SUBACK lost")
                        3 -> false
                        else -> client.subscribe(filters)
                    }
                }
            }
            startForeground(engine)
            for (wait in listOf(1_201L, 2_401L, 4_801L)) {
                assertFalse((engine.state.value.connection as ConnectionState.Error).permanent)
                advanceTimeBy(wait)
                drain()
            }
            assertEquals(4, clients.size)
            ack()
            assertTrue(engine.state.value.macs.getValue(id).online)
            engine.shutdown()
        }
    }

    @Test
    fun backgroundDuringConnectRestoresNegotiatedPingIntervalAndBriefSessionsBackOff() = runTest {
        with(Lab(this)) {
            setup(id)
            val connected = CompletableDeferred<Unit>()
            val intervals = mutableListOf<Int?>()
            val engine = engine { client ->
                object : MqttClient by client {
                    override suspend fun connect(config: MqttConfig) {
                        if (clients.size == 1) assertEquals(KEEPALIVE_SECS, config.proactivePingIntervalSecs)
                        connected.await()
                        client.connect(config)
                    }

                    override fun setProactivePingIntervalSecs(seconds: Int?) {
                        intervals.add(seconds)
                        client.setProactivePingIntervalSecs(seconds)
                    }
                }
            }
            startForeground(engine)
            assertEquals(ConnectionState.Connecting, engine.state.value.connection)
            engine.setForeground(false)
            connected.complete(Unit)
            drain()
            assertNull(intervals.single())
            clients.single().drop()
            advanceTimeBy(1_201)
            drain()
            assertEquals(2, clients.size)
            clients.last().drop()
            advanceTimeBy(1_201)
            drain()
            assertEquals(2, clients.size)
            advanceTimeBy(1_201)
            drain()
            assertEquals(3, clients.size)
            assertEquals(listOf<Int?>(null, null, null), intervals)
            engine.shutdown()
        }
    }

    @Test
    fun trafficCheckpointsByTimeSizeAndLifecycleWithoutWritingPerFrame() = runTest {
        with(Lab(this)) {
            vault.saveBroker(BrokerConfig("broker.invalid", 8883, 0, USER, "fixture", RELAY))
            val writes = mutableListOf<TrafficLedger>()
            val tracking = object : LocalStore by store {
                override fun saveTrafficLedger(ledger: TrafficLedger) {
                    writes.add(ledger)
                    store.saveTrafficLedger(ledger)
                }
            }
            val engine = engine(local = tracking)
            startForeground(engine)
            fun frame(bytes: Long) {
                engine.post { engine.recordTraffic("broker.invalid", MqttTraffic(bytesIn = bytes, msgsIn = 1)) }
            }
            repeat(12) { frame(100) }
            drain()
            assertEquals(1_200uL, engine.state.value.trafficLedger.records.single().bytesIn)
            assertTrue(writes.isEmpty())
            advanceTimeBy(15_000)
            drain()
            assertEquals(12uL, writes.single().records.single().msgsIn)
            frame(256 * 1024L)
            drain()
            assertEquals(2, writes.size)
            frame(200)
            engine.setForeground(false)
            assertEquals(3, writes.size)
            frame(300)
            engine.reconnect()
            assertEquals(4, writes.size)
            frame(400)
            engine.shutdown()
            assertEquals(5, writes.size)
            assertEquals(264_244uL, store.trafficLedger().records.single().bytesIn)
        }
    }

    @Test
    fun invalidCredentialEncodingReportsPermanentErrorUntilCredentialsChange() = runTest {
        with(Lab(this)) {
            setup(id)
            val valid = vault.broker!!
            vault.saveBroker(valid.copy(password = "private\u0000value"))
            val engine = engine()
            val errors = mutableListOf<EngineEvent.Error>()
            backgroundScope.launch { engine.events.filterIsInstance<EngineEvent.Error>().collect { errors.add(it) } }
            startForeground(engine)
            val failure = engine.state.value.connection as ConnectionState.Error
            assertTrue(failure.permanent)
            assertFalse(failure.reason.contains("private"))
            assertEquals(EngineEvent.Error(failure.reason), errors.single())
            advanceTimeBy(121_000)
            assertEquals(1, clients.size)
            vault.saveBroker(valid)
            engine.reconnect()
            ack()
            assertTrue(engine.state.value.macs.getValue(id).online)
            engine.shutdown()
        }
    }

    @Test
    fun permanentBrokerRefusalStopsReconnects() = runTest {
        with(Lab(this)) {
            setup(id)
            vault.saveBroker(vault.broker!!.copy(password = "wrong"))
            val engine = engine()
            startForeground(engine)
            assertTrue((engine.state.value.connection as ConnectionState.Error).permanent)
            advanceTimeBy(121_000)
            assertEquals(1, clients.size)
            engine.shutdown()
        }
    }

    @Test
    fun foregroundPresencePrecedesSnapshotAndWarmResumeReopensViews() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            val hello = all<Hello>().single()
            assertFalse(hello.deferSync)
            assertTrue(hello.bgMqttPush && hello.sessionMarks && hello.inlineAssets && hello.messageRefs && hello.agentRefs)
            assertNull(retained())
            receive(HelloAck("other", "epoch", "Studio", CAPS, SlotInfo(true, false)))
            assertNull(retained())
            ack()
            assertEquals(Presence(1, NOW / 1000, "phone", fg = 1), retained())
            assertFalse(engine.state.value.macs.getValue(id).fullSynced)
            inbox()
            assertTrue(engine.state.value.macs.getValue(id).fullSynced)
            engine.openWatch(id, "a")
            engine.openWatch(id, "b")
            assertTrue(runCatching { engine.openWatch(id, "c") }.isFailure)
            repeat(5) { engine.setFollow(id, "a$it", true) }
            assertTrue(runCatching { engine.setFollow(id, "six", true) }.isFailure)
            engine.selectTodoSource(TodoSource.Mac(id))
            engine.setForeground(false)
            assertEquals(Presence(1, NOW / 1000, "phone"), retained())
            engine.setForeground(true)
            assertEquals(1, retained()?.fg)
            assertEquals(1, clients.size)
            assertEquals(1, all<Hello>().size)
            assertEquals(4, all<WatchOpen>().size)
            assertEquals(listOf(true, false, true), all<TodoWatch>().map { it.on })
            engine.shutdown()
            assertEquals(0, retained()?.o)
        }
    }

    @Test
    fun coldBackgroundUsesPerMacDisplayedIdsAndRequiresANewFullHello() = runTest {
        with(Lab(this)) {
            val second = randomDeviceId()
            setup(id, second)
            repeat(65) { store.setDisplayed(id, "r$it", true) }
            store.setDisplayed(second, "other", true)
            val engine = engine()
            engine.start()
            drain()
            assertEquals(Presence(1, NOW / 1000, "phone"), retained())
            val hello = all<Hello>().single()
            assertTrue(hello.deferSync && hello.displayedOverflow && hello.bgMqttPush)
            assertEquals((0..63).map { "r$it" }, hello.displayedRequestIds)
            assertEquals(listOf("other"), all<Hello>(second).single().displayedRequestIds)
            assertEquals(presence, messages.first().topic)
            ack()
            ack(second)
            val mac = engine.state.value.macs.getValue(id)
            assertTrue(mac.notificationReady && mac.syncDeferred && !mac.fullSynced)
            clients.single().drop()
            drain()
            advanceTimeBy(1_201)
            drain()
            assertEquals(2, clients.size)
            assertTrue(all<Hello>().last().deferSync)
            ack()
            engine.setForeground(true)
            val full = all<Hello>().last()
            assertFalse(full.deferSync || full.displayedOverflow)
            assertTrue(full.displayedRequestIds.isEmpty())
            assertEquals(0, retained()?.fg)
            ack()
            assertEquals(1, retained()?.fg)
            inbox()
            assertTrue(store.displayedRequestIds(id).isEmpty())
            assertEquals(listOf("other"), store.displayedRequestIds(second))
            engine.shutdown()
        }
    }

    @Test
    fun m1OnlyAdvertisesImplementedFeaturesAndDisconnectsCleanly() = runTest {
        with(Lab(this, DeliveryMode.FOREGROUND_ONLY)) {
            setup(id)
            val engine = engine(FeatureCapabilities.M1)
            startForeground(engine)
            val hello = all<Hello>().single()
            assertTrue(hello.binary && hello.compression && hello.inlineSnapshot && hello.trafficUsage && hello.bgMqttPush)
            assertFalse(hello.lifecycleResults || hello.leanAgents || hello.leanWatch || hello.inlineAssets ||
                hello.sessionMarks || hello.messageRefs || hello.agentRefs)
            ack()
            val caps = engine.state.value.macs.getValue(id).caps
            assertFalse(caps.watch || caps.todos || caps.sessionMarks || caps.sessionHistory || caps.newTask)
            assertTrue(caps.pushProbe && caps.bgMqttPush && caps.batchNoteAck)
            engine.setForeground(false)
            assertEquals(Presence(0, NOW / 1000, "phone"), retained())
            assertEquals(ConnectionState.Disconnected, engine.state.value.connection)
            engine.shutdown()
        }
    }

    @Test
    fun authenticatedPushDeduplicatesAndTombstonesWhilstAcknowledgingRedelivery() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine()
            engine.start()
            ack()
            fun delivery(eid: String, kind: String = "ask") = PushDeliver(eid, "alert", "rq-r",
                PushPlain(kind, "Studio", "Codex", "SampleApp", "Ready", NOW, eid = eid, rid = "r"))
            receive(delivery("a"))
            receive(delivery("a"))
            receive(delivery("b", "resolved"))
            receive(delivery("c"))
            receive(delivery("probe", "probe"))
            receive(delivery("bad").copy(eventId = "mismatch"))
            receive(delivery("stale"), ts = NOW - CLOCK_SKEW_MS - 1)
            assertEquals(listOf("a", "a", "b", "c"), all<PushAck>().map { it.eventId })
            assertEquals(listOf(EngineEvent.NotificationReceived(id, delivery("a")), EngineEvent.NotificationCancelled(id, "r")), events)
            assertTrue(store.isResolved(id, "r"))
            assertTrue(all<RequestAck>().isEmpty() && all<RequestSeen>().isEmpty())
            engine.shutdown()
        }
    }

    @Test
    fun rejectedNotificationAndCancellationStayEligibleForRedelivery() = runTest {
        with(Lab(this)) {
            setup(id)
            var accept = false
            val engine = engine(onNotificationEvent = { event ->
                events.add(event)
                accept
            })
            val delivered = mutableListOf<EngineEvent>()
            backgroundScope.launch { engine.events.collect { delivered.add(it) } }
            engine.start()
            ack()
            val plain = PushPlain("ask", "Studio", "Codex", "SampleApp", "Ready", NOW, eid = "a", rid = "r")
            val alert = PushDeliver("a", "alert", "rq-r", plain)
            val resolved = PushDeliver("b", "replace", "rq-r", plain.copy(k = "resolved", eid = "b"))
            receive(alert)
            assertEquals(PushDisposition.ACCEPTED, store.checkPush(id, plain, "rq-r", NOW))
            assertTrue(all<PushAck>().isEmpty())
            assertTrue(delivered.isEmpty())
            accept = true
            receive(alert)
            receive(alert)
            assertEquals(PushDisposition.DUPLICATE, store.checkPush(id, plain, "rq-r", NOW))
            assertEquals(2, events.size)
            assertEquals(listOf("a", "a"), all<PushAck>().map { it.eventId })
            accept = false
            receive(resolved)
            assertFalse(store.isResolved(id, "r"))
            assertEquals(2, all<PushAck>().size)
            accept = true
            receive(resolved)
            receive(alert.copy(eventId = "c", payload = plain.copy(eid = "c")))
            assertTrue(store.isResolved(id, "r"))
            assertEquals(4, events.size)
            assertEquals(listOf("a", "a", "b", "c"), all<PushAck>().map { it.eventId })
            assertEquals(listOf(EngineEvent.NotificationReceived(id, alert), EngineEvent.NotificationCancelled(id, "r")), delivered)
            engine.shutdown()
        }
    }

    @Test
    fun mqttInspectionTrayMutationAndCommitShareTheIngressLock() = runTest {
        with(Lab(this)) {
            setup(id)
            val lock = Any()
            val steps = mutableListOf<String>()
            val tracking = object : LocalStore by store {
                override fun checkPush(macId: String, plain: PushPlain, collapseId: String?, nowMs: Long): PushDisposition {
                    assertTrue(Thread.holdsLock(lock))
                    steps.add("inspect")
                    return store.checkPush(macId, plain, collapseId, nowMs)
                }

                override fun recordPush(macId: String, plain: PushPlain, collapseId: String?, nowMs: Long): PushDisposition {
                    assertTrue(Thread.holdsLock(lock))
                    steps.add("commit")
                    return store.recordPush(macId, plain, collapseId, nowMs)
                }
            }
            val engine = PhoneEngine(vault, tracking, dispatcher = StandardTestDispatcher(testScheduler),
                nowMs = { NOW }, notificationLock = lock, onNotificationEvent = {
                    assertTrue(Thread.holdsLock(lock))
                    steps.add(if (it is EngineEvent.NotificationCancelled) "cancel" else "post")
                })
            val plain = PushPlain("ask", "Studio", "Codex", "SampleApp", "Ready", NOW, eid = "a", rid = "r")
            engine.onIncomingPushDeliver(id, PushDeliver("a", "alert", "rq-r", plain))
            engine.onIncomingPushDeliver(id, PushDeliver("b", "replace", "rq-r", plain.copy(k = "resolved", eid = "b")))
            assertEquals(listOf("inspect", "post", "commit", "inspect", "cancel", "commit"), steps)
            assertTrue(store.isResolved(id, "r"))
            engine.shutdown()
        }
    }

    @Test
    fun headlessDeliveryChecksFreshnessAndCommitsAcceptedEvents() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine(onNotificationEvent = null)
            engine.start()
            ack()
            val plain = PushPlain("ask", "Studio", "Codex", "SampleApp", "Ready", NOW, eid = "a", rid = "r")
            val alert = PushDeliver("a", "alert", "rq-r", plain)
            receive(alert.copy(payload = plain.copy(ts = NOW - PUSH_FRESHNESS_PAST_MS - 1)))
            assertTrue(all<PushAck>().isEmpty())
            receive(alert)
            assertEquals(PushDisposition.DUPLICATE, store.checkPush(id, plain, "rq-r", NOW))
            assertEquals(PushAck("a"), all<PushAck>().single())
            engine.shutdown()
        }
    }

    @Test
    fun trayReconciliationUsesOnlyAcceptedSnapshotsForOneMac() = runTest {
        with(Lab(this, DeliveryMode.FOREGROUND_ONLY)) {
            val second = randomDeviceId()
            setup(id, second)
            val snapshots = mutableListOf<EngineEvent.InboxSynced>()
            val engine = engine(onNotificationEvent = { events.add(it); false })
            backgroundScope.launch { engine.events.filterIsInstance<EngineEvent.InboxSynced>().collect { snapshots.add(it) } }
            startForeground(engine)
            ack()
            assertTrue(snapshots.isEmpty())
            receive(InboxSnapshot("stale", 4u, emptyList()))
            inbox()
            receive(InboxSnapshot("epoch", 1u, emptyList()))
            assertEquals(listOf(EngineEvent.InboxSynced(id, setOf("r"))), snapshots)
            ack(second)
            receive(InboxSnapshot("epoch", 1u, emptyList()), second)
            engine.submitAnswer(id, "r", listOf(AnswerItem(0, text = "Yes")))
            receive(InboxSnapshot("epoch", 4u, emptyList()))
            assertNotNull(engine.state.value.request(id, "r"))
            assertEquals(EngineEvent.InboxSynced(second, emptySet()), snapshots[1])
            assertEquals(EngineEvent.InboxSynced(id, emptySet()), snapshots[2])
            engine.setForeground(false)
            engine.setForeground(true)
            drain()
            assertEquals(3, snapshots.size)
            assertEquals(snapshots, events.filterIsInstance<EngineEvent.InboxSynced>())
            engine.shutdown()
        }
    }

    @Test
    fun snapshotOmissionCannotTombstoneANewerAlertOrACachedRequest() = runTest {
        with(Lab(this, DeliveryMode.HYBRID)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            ack()
            inbox()
            val live = PushPlain("ask", "Studio", "Codex", "SampleApp", "Ready", NOW, eid = "live", rid = "new")
            store.recordPush(id, live, "rq-new", NOW)
            store.setDisplayed(id, "new", true)
            store.setDisplayed(id, "r", true)
            receive(InboxSnapshot("epoch", 4u, emptyList()))
            assertTrue(store.displayedRequestIds(id).isEmpty())
            assertFalse(store.isResolved(id, "new"))
            assertFalse(store.isResolved(id, "r"))
            assertEquals(PushDisposition.ACCEPTED, store.checkPush(id, live.copy(eid = "later"), "rq-new", NOW))
            receive(RequestResolved(5u, "new", "cancelled"))
            assertTrue(store.isResolved(id, "new"))
            engine.shutdown()
        }
    }

    @Test
    fun unpairAndForgetEmitScopedCleanupEvenWithoutDisplayedRequests() = runTest {
        with(Lab(this)) {
            val other = randomDeviceId()
            setup(id, other, randomDeviceId())
            val engine = engine()
            val cleanup = mutableListOf<EngineEvent.MacUnpaired>()
            backgroundScope.launch { engine.events.filterIsInstance<EngineEvent.MacUnpaired>().collect { cleanup.add(it) } }
            startForeground(engine)
            ack()
            engine.unpairMac(id)
            drain()
            assertNull(vault.pairing(id))
            assertNotNull(vault.pairing(other))
            assertEquals(listOf(EngineEvent.MacUnpaired(id)), cleanup)
            store.setDisplayed(other, "r", true)
            engine.forgetAll()
            drain()
            assertTrue(vault.pairings.isEmpty())
            assertTrue(store.displayedRequestIds(other).isEmpty())
            assertEquals(listOf(EngineEvent.MacUnpaired(id), EngineEvent.MacUnpaired(null)), cleanup)
            assertEquals(cleanup, events.filterIsInstance<EngineEvent.MacUnpaired>())
            engine.shutdown()
        }
    }

    @Test
    fun fcmProbeReceiptSurvivesOfflineAndReusesRegistrationGeneration() = runTest {
        with(Lab(this, DeliveryMode.FCM)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            engine.registerPushHandle("fcm", "v2.handle", "prod", NOW / 1000 + 500, "digest", "$RELAY/")
            assertTrue(all<PushRegister>().isEmpty())
            ack()
            assertEquals(false, all<PushRegister>().single().verified)
            receive(PushState("ok", "fcm", false, 8u))
            assertEquals(8uL, engine.state.value.macs.getValue(id).pushState?.regGeneration)
            assertNull(vault.pushRegistration(RELAY)?.verifiedByMac?.get(id))
            val nonce = engine.startFcmProbe(id)
            assertEquals(PushProbe(nonce, 8u, 12u), all<PushProbe>().single())
            assertEquals(probes, all<PushProbe>())
            engine.setForeground(false)
            vault.savePendingProbeAck(PendingProbeAck(id, nonce, 8, NOW, true))
            engine.flushPendingProbeAcks()
            assertEquals(1, vault.pendingProbeAcks.size)
            engine.setForeground(true)
            ack()
            assertEquals(1, all<PushRegister>().size)
            assertEquals(PushProbeAck(nonce, 8u), all<PushProbeAck>().single())
            assertTrue(vault.pendingProbeAcks.isEmpty())
            receive(PushState("ok", "fcm", true, 8u))
            assertEquals(8L, vault.pushRegistration(RELAY)?.verifiedByMac?.get(id))
            assertEquals("verified", engine.state.value.macs.getValue(id).probeStatus)
            engine.setDeliveryMode(DeliveryMode.FOREGROUND_ONLY)
            assertEquals(PushUnregister(8u), all<PushUnregister>().single())
            engine.shutdown()
        }
    }

    @Test
    fun receivedAndAcceptedProbesExpireAndLateProgressCannotReviveThem() = runTest {
        with(Lab(this, DeliveryMode.FCM)) {
            setup(id)
            var now = NOW
            val engine = engine(clock = { now })
            startForeground(engine)
            ack()
            engine.registerPushHandle("fcm", "v2.handle", "prod", NOW / 1000 + 500, "digest", RELAY)
            val state = PushState("ok", "fcm", false, 8u)
            receive(state)
            fun phase() = engine.state.value.macs.getValue(id).probeStatus
            val nonce = engine.startFcmProbe(id)
            vault.savePendingProbeAck(PendingProbeAck(id, nonce, 8, now, true))
            engine.flushPendingProbeAcks()
            assertEquals("received", phase())
            now += 60_000
            advanceTimeBy(60_000)
            drain()
            assertEquals("timeout", phase())
            for (status in listOf("accepted", "sent", "received")) {
                receive(state.copy(probeStatus = status))
                assertEquals("timeout", phase())
            }
            engine.startFcmProbe(id)
            receive(state.copy(probeStatus = "accepted"))
            assertEquals("accepted", phase())
            // The wall clock can pass the deadline before Android resumes the delayed coroutine.
            now += 60_001
            receive(state.copy(probeStatus = "sent"))
            assertEquals("timeout", phase())
            receive(state.copy(verified = true))
            assertEquals("verified", phase())
            engine.shutdown()
        }
    }

    @Test
    fun repeatProbeOnVerifiedRegistrationTracksCurrentProbePhaseIndependently() = runTest {
        with(Lab(this, DeliveryMode.FCM)) {
            val second = randomDeviceId()
            setup(id, second)
            val engine = engine()
            startForeground(engine)
            ack()
            ack(second)
            engine.registerPushHandle("fcm", "v2.verified", "prod", NOW / 1000 + 300, "digest", RELAY)
            val verifiedState = PushState("ok", "fcm", true, 4u)
            receive(verifiedState)
            fun phase() = engine.state.value.macs.getValue(id).probeStatus
            assertEquals("verified", phase())

            // Starting a new probe on an already-verified generation must not short-circuit on old verified=true.
            engine.startFcmProbe(id)
            assertEquals("scheduled", phase())
            receive(verifiedState.copy(probeStatus = "sent"))
            assertEquals("sent", phase())
            receive(verifiedState.copy(probeStatus = "accepted"))
            assertEquals("accepted", phase())
            receive(verifiedState.copy(probeStatus = "failed"))
            assertEquals("failed", phase())

            // Only clearing probeStatus (gateway on_push_probe_ack) confirms the repeat probe.
            engine.startFcmProbe(id)
            receive(verifiedState.copy(probeStatus = "accepted"))
            assertEquals("accepted", phase())
            receive(verifiedState.copy(probeStatus = null))
            assertEquals("verified", phase())

            // Device ACK arriving before the relay HTTP response produces verified=true + probeStatus="accepted",
            // even if a replayed "sent" status arrives during reconnect hello in between.
            val repeatNonce = engine.startFcmProbe(id)
            vault.savePendingProbeAck(PendingProbeAck(id, repeatNonce, 4, NOW, true))
            engine.flushPendingProbeAcks()
            assertEquals("received", phase())
            receive(verifiedState.copy(probeStatus = "sent"))
            assertEquals("received", phase())
            receive(verifiedState.copy(probeStatus = "accepted"))
            assertEquals("verified", phase())

            // Same ACK-before-HTTP ordering on an initially unverified generation must also complete immediately.
            val unverifiedState = PushState("ok", "fcm", false, 6u)
            receive(unverifiedState, second)
            engine.startFcmProbe(second)
            receive(unverifiedState.copy(verified = true, probeStatus = "accepted"), second)
            assertEquals("verified", engine.state.value.macs.getValue(second).probeStatus)
            engine.shutdown()
        }
    }

    @Test
    fun scopedManualFcmRefreshPreservesOtherPairedMacVerification() = runTest {
        with(Lab(this, DeliveryMode.FCM)) {
            val second = randomDeviceId()
            setup(id, second)
            var now = NOW
            val engine = engine(clock = { now })
            startForeground(engine)
            ack()
            ack(second)
            engine.registerPushHandle("fcm", "v2.shared", "prod", NOW / 1000 + 500, "digest", RELAY)
            receive(PushState("ok", "fcm", true, 3u), id)
            receive(PushState("ok", "fcm", true, 7u), second)
            assertEquals(3L, vault.pushRegistration(RELAY)?.verifiedByMac?.get(id))
            assertEquals(7L, vault.pushRegistration(RELAY)?.verifiedByMac?.get(second))

            // Scoped manual refresh for Mac A must re-register only Mac A while Mac B retains its original expiry.
            engine.registerPushHandle("fcm", "v2.fresh", "prod", NOW / 1000 + 900, "digest", RELAY, force = true, targetMacId = id)
            assertNull(vault.pushRegistration(RELAY)?.verifiedByMac?.get(id))
            assertEquals(7L, vault.pushRegistration(RELAY)?.verifiedByMac?.get(second))
            assertEquals(NOW / 1000 + 500, vault.pushRegistration(RELAY)?.expiresAtForMac(second))
            assertEquals(true, engine.state.value.macs.getValue(second).pushState?.verified)
            assertEquals(2, all<PushRegister>(id).size)
            assertEquals(1, all<PushRegister>(second).size)
            receive(PushState("ok", "fcm", true, 4u), id)
            assertEquals(NOW / 1000 + 900, vault.pushRegistration(RELAY)?.expiresAtForMac(id))
            engine.shutdown()

            // After Mac B's original handle expires (NOW + 501), restart must re-register Mac B while keeping Mac A live.
            now = NOW + 501_000
            val reopened = engine(clock = { now })
            startForeground(reopened)
            ack(ts = now)
            ack(second, ts = now)
            assertEquals(true, reopened.state.value.macs.getValue(id).pushState?.verified)
            assertNull(reopened.state.value.macs.getValue(second).pushState)
            assertEquals(2, all<PushRegister>(id).size)
            assertEquals(2, all<PushRegister>(second).size)
            assertEquals("v2.fresh", all<PushRegister>(second).last().handle)
            reopened.shutdown()
        }
    }

    @Test
    fun retainingVerifiedHandleAndDisablingOnlyTheDeviceWideFcmRoute() = runTest {
        with(Lab(this, DeliveryMode.HYBRID)) {
            setup(id)
            var disabled = 0
            val engine = engine(onPushDisabled = { disabled++ })
            startForeground(engine)
            ack()
            suspend fun register() = engine.registerPushHandle("fcm", "v2.handle", "prod", NOW / 1000 + 30, "digest", RELAY)
            register()
            receive(PushState("ok", "fcm", true, 8u))
            register()
            engine.registerPushHandle("fcm", "v2.early", "prod", NOW / 1000 + 600, "digest", RELAY)
            assertEquals(1, all<PushRegister>().size)
            assertEquals("v2.handle", vault.pushRegistration(RELAY)?.handle)
            assertEquals(8L, vault.pushRegistration(RELAY)?.verifiedByMac?.get(id))
            // Explicit user refresh must replace even an active verified handle so pre-expiry renewal works.
            engine.registerPushHandle("fcm", "v2.manual", "prod", NOW / 1000 + 600, "digest", RELAY, force = true)
            assertEquals("v2.manual", all<PushRegister>().last().handle)
            assertTrue(vault.pushRegistration(RELAY)!!.verifiedByMac.isEmpty())
            receive(PushState("ok", "fcm", true, 9u))
            engine.registerPushHandle("fcm", "v2.rotated", "prod", NOW / 1000 + 600, "new-digest", RELAY)
            assertEquals("v2.rotated", all<PushRegister>().last().handle)
            assertTrue(vault.pushRegistration(RELAY)!!.verifiedByMac.isEmpty())
            engine.unregisterPush(id)
            assertEquals(0, disabled)
            engine.setDeliveryMode(DeliveryMode.FCM)
            assertEquals(0, disabled)
            engine.setDeliveryMode(DeliveryMode.FOREGROUND_ONLY)
            assertEquals(1, disabled)
            register()
            assertNull(vault.pushRegistration(RELAY))
            engine.shutdown()
        }
    }

    @Test
    fun registrationSurvivesRestartAndUnregisterStaysScopedToOneMac() = runTest {
        with(Lab(this, DeliveryMode.HYBRID)) {
            val second = randomDeviceId()
            setup(id, second)
            val first = engine()
            startForeground(first)
            ack()
            ack(second)
            first.registerPushHandle("fcm", "v2.test", "prod", NOW / 1000 + 500, "test", RELAY)
            receive(PushState("ok", "fcm", true, 2u))
            receive(PushState("ok", "fcm", true, 7u), second)
            first.shutdown()
            val restored = engine()
            startForeground(restored)
            ack()
            ack(second)
            assertEquals(PushState("ok", "fcm", true, 2u), restored.state.value.macs.getValue(id).pushState)
            restored.unregisterPush(id)
            assertEquals(PushUnregister(2u), all<PushUnregister>().single())
            restored.reconnect()
            ack()
            ack(second)
            assertEquals(1, all<PushRegister>(id).size)
            assertTrue(all<PushUnregister>(second).isEmpty())
            assertEquals(7L, vault.pushRegistration(RELAY)?.verifiedByMac?.get(second))
            restored.shutdown()
        }
    }

    @Test
    fun backgroundRestartRestoresVerifiedGenerationOnlyForTheMacThatPassedTheProbe() = runTest {
        with(Lab(this, DeliveryMode.HYBRID)) {
            val other = randomDeviceId()
            setup(id, other)
            val first = engine()
            startForeground(first)
            ack()
            ack(other)
            first.registerPushHandle("fcm", "v2.handle", "prod", NOW / 1000 + 500, "digest", RELAY)
            receive(PushState("ok", "fcm", true, 2u))
            receive(PushState("ok", "fcm", false, 7u), other)
            first.shutdown()

            val restored = engine()
            restored.start()
            val macs = restored.state.value.macs
            assertEquals(PushState("ok", "fcm", true, 2u), macs.getValue(id).pushState)
            assertEquals("verified", macs.getValue(id).probeStatus)
            assertNotEquals(true, macs.getValue(other).pushState?.verified)
            assertNull(macs.getValue(other).probeStatus)
            ack()
            assertEquals(1, all<PushRegister>().size)
            restored.shutdown()
        }
    }

    @Test
    fun expiredOrNonFcmHandleCannotRestoreVerification() = runTest {
        with(Lab(this, DeliveryMode.FCM)) {
            setup(id)
            val expired = CachedPushRegistration(RELAY, "fcm", "digest", "fcm_token", "prod", "v2.handle",
                NOW / 1000, mapOf(id to 3L))
            for (reg in listOf(expired, expired.copy(provider = "apns", expiresAtSec = NOW / 1000 + 500))) {
                vault.savePushRegistration(reg)
                val restored = engine()
                startForeground(restored)
                ack()
                assertNull(restored.state.value.macs.getValue(id).pushState)
                assertTrue(all<PushRegister>().isEmpty())
                assertTrue(runCatching { restored.startFcmProbe(id) }.isFailure)
                restored.shutdown()
            }
        }
    }

    @Test
    fun pendingUnregisterSurvivesRestartAndClearsPerMacOnPubAck() = runTest {
        with(Lab(this, DeliveryMode.FCM)) {
            val second = randomDeviceId()
            setup(id, second)
            val first = engine()
            first.start()
            first.unregisterPush()
            assertEquals(setOf(id, second), store.preferences.pendingPushUnregisterMacIds)
            first.shutdown()

            val interrupted = engine { client ->
                object : MqttClient by client {
                    override val events = client.events.filterNot { it is MqttEvent.PubAck }
                }
            }
            startForeground(interrupted)
            ack()
            assertEquals(1, all<PushUnregister>().size)
            assertEquals(setOf(id, second), store.preferences.pendingPushUnregisterMacIds)
            interrupted.shutdown()

            val restored = engine()
            startForeground(restored)
            ack()
            assertEquals(2, all<PushUnregister>().size)
            assertEquals(setOf(second), store.preferences.pendingPushUnregisterMacIds)
            ack(second)
            assertEquals(1, all<PushUnregister>(second).size)
            assertTrue(store.preferences.pendingPushUnregisterMacIds.isEmpty())
            restored.reconnect()
            ack()
            assertEquals(2, all<PushUnregister>().size)
            restored.shutdown()
        }
    }

    @Test
    fun goneInvalidatesVerificationAndAllowsRegistrationAgain() = runTest {
        with(Lab(this, DeliveryMode.HYBRID)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            ack()
            suspend fun register() = engine.registerPushHandle("fcm", "v2.handle", "prod", NOW / 1000 + 500, "digest", RELAY)
            register()
            receive(PushState("ok", "fcm", true, 8u))
            receive(PushState("gone", "fcm", true, 7u))
            assertEquals(8L, vault.pushRegistration(RELAY)?.verifiedByMac?.get(id))
            receive(PushState("gone", "fcm", true, 8u))
            val mac = engine.state.value.macs.getValue(id)
            assertEquals(false, mac.pushState?.verified)
            assertNull(mac.probeStatus)
            assertNull(vault.pushRegistration(RELAY)?.verifiedByMac?.get(id))
            assertTrue(runCatching { engine.startFcmProbe(id) }.isFailure)
            register()
            assertEquals(listOf(false, false), all<PushRegister>().map { it.verified })
            receive(PushState("ok", "fcm", false, 9u))
            assertEquals(9uL, engine.state.value.macs.getValue(id).pushState?.regGeneration)
            assertNull(vault.pushRegistration(RELAY)?.verifiedByMac?.get(id))
            engine.shutdown()
        }
    }

    @Test
    fun unifiedPushRegistersWithWebPushKeysVerifiesViaProbeAndUnregistersOnModeChange() = runTest {
        with(Lab(this, DeliveryMode.UNIFIED_PUSH)) {
            setup(id)
            var unifiedDisabledCalls = 0
            val engine = engine(onUnifiedPushDisabled = { unifiedDisabledCalls++ })
            startForeground(engine)
            ack()

            val keys = WebPushCrypto.generateKeys()
            val endpoint = "https://ntfy.example.com/up_test"
            engine.registerPushHandle(
                provider = "unifiedpush",
                handle = endpoint,
                env = "direct",
                expiresAtSec = NOW / 1000 + 86_400,
                tokenDigest = "up-digest",
                relayUrl = UNIFIED_PUSH_VAULT_KEY,
                p256dh = keys.p256dh,
                auth = keys.auth,
            )

            val reg = all<PushRegister>().single()
            assertEquals("unifiedpush", reg.provider)
            assertEquals(endpoint, reg.handle)
            assertEquals(false, reg.verified)
            assertEquals(keys.p256dh, reg.p256dh)
            assertEquals(keys.auth, reg.auth)

            receive(PushState("ok", "unifiedpush", false, 3u))
            val nonce = engine.startPushProbe(id, delaySecs = 5)
            assertEquals(nonce, probes.single().probeNonce)
            assertEquals(3uL, probes.single().regGeneration)
            receive(PushState("ok", "unifiedpush", false, 3u, "accepted"))
            vault.savePendingProbeAck(PendingProbeAck(id, nonce, 3L, NOW, wasBackgroundLocked = true))
            engine.flushPendingProbeAcks()
            assertEquals(nonce, all<PushProbeAck>().single().probeNonce)
            receive(PushState("ok", "unifiedpush", true, 3u))

            val mac = engine.state.value.macs.getValue(id)
            assertEquals(true, mac.pushState?.verified)
            assertEquals("verified", mac.probeStatus)
            assertEquals(3L, vault.pushRegistration(UNIFIED_PUSH_VAULT_KEY)?.verifiedByMac?.get(id))

            // Switching out of UNIFIED_PUSH sends PushUnregister and disables local distributor registration.
            engine.setDeliveryMode(DeliveryMode.FOREGROUND_ONLY)
            assertEquals(1, all<PushUnregister>().size)
            assertEquals(1, unifiedDisabledCalls)
            assertNull(vault.pushRegistration(UNIFIED_PUSH_VAULT_KEY))
            engine.shutdown()
        }
    }

    @Test
    fun durableOutboxReplaysTheSameAnswerWithAFreshEnvelope() = runTest {
        with(Lab(this)) {
            setup(id)
            val first = engine()
            startForeground(first)
            ack()
            inbox()
            first.saveDraft(id, "r", Draft(listOf(DraftAnswer(text = "Proceed"))))
            val logical = first.submitAnswer(id, "r", listOf(AnswerItem(0, text = "Proceed")))
            assertEquals(logical, store.outboxItems().single().clientMsgId)
            first.shutdown()
            val second = engine()
            startForeground(second)
            ack()
            assertEquals(1, all<AnswerSubmit>().size)
            receive(InboxSnapshot("epoch", 4u, emptyList()))
            val sends = sent().map { it.head }.filter { it.t == WireType.ANSWER_SUBMIT }
            assertEquals(2, sends.size)
            assertNotEquals(sends.first().i, sends.last().i)
            assertEquals(sends.first().b, sends.last().b)
            assertEquals(logical, (WireCodec.decode(sends.last()) as AnswerSubmit).clientMsgId)
            receive(AnswerAck(logical, "r", "accepted"))
            assertTrue(store.outboxItems().isEmpty())
            assertNull(store.draft(id, "r"))
            assertEquals("Proceed", second.state.value.history.single().answers.single().text)
            second.shutdown()
        }
    }

    @Test
    fun remoteResolutionClearsRejectedAnswerAndClosesTheRequest() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            ack()
            inbox()
            engine.openRequest(id, "r")
            val client = engine.submitAnswer(id, "r", listOf(AnswerItem(0, text = "No")))
            receive(AnswerAck(client, "r", "invalid", "Updated question"))
            assertEquals("Updated question", store.outboxItems().single().failure)
            assertNotNull(engine.state.value.request(id, "r"))
            receive(RequestResolved(4u, "r", "answeredElsewhere", by = "Tablet"))
            val state = engine.state.value
            assertTrue(state.outbox.isEmpty() && store.outboxItems().isEmpty())
            assertTrue(state.inbox.isEmpty() && store.cachedRequests().isEmpty())
            assertNull(state.activeRequest)
            assertEquals(0, state.macs.getValue(id).pendingCount)
            assertEquals(HistoryOutcome.ANSWERED_ELSEWHERE, state.history.single().outcome)
            assertEquals("Tablet", state.history.single().by)
            engine.shutdown()
        }
    }

    @Test
    fun snapshotAfterRestartDiscardsOnlyTheFailedSubmissionForTheResolvedRequest() = runTest {
        with(Lab(this)) {
            setup(id)
            val first = engine()
            startForeground(first)
            ack()
            inbox()
            val view = first.state.value.inbox.single().view!!
            receive(RequestNew(4u, view.copy(id = "other"), true))
            for (rid in listOf("r", "other")) {
                val client = first.submitAnswer(id, rid, listOf(AnswerItem(0, text = "No")))
                receive(AnswerAck(client, rid, "invalid"))
            }
            val other = first.state.value.request(id, "other")!!.summary
            first.shutdown()
            val restored = engine()
            startForeground(restored)
            ack()
            val result = ResolvedOutcome("r", "expired", NOW - 10)
            receive(InboxSnapshot("epoch", 5u, listOf(other), resolvedOutcomes = listOf(result)))
            val state = restored.state.value
            assertEquals("other", state.inbox.single().requestId)
            assertEquals("other", (store.outboxItems().single().message() as AnswerSubmit).requestId)
            assertEquals("invalid", state.outbox.single().failure)
            assertEquals(HistoryOutcome.EXPIRED, state.history.single().outcome)
            assertEquals(NOW - 10, state.history.single().finishedAtMs)
            restored.shutdown()
        }
    }

    @Test
    fun resolutionWhileAwaitingAckFinishesIfSubmissionIsRejectedOrDiscarded() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            ack()
            inbox()
            val view = engine.state.value.inbox.single().view!!
            receive(RequestNew(4u, view.copy(id = "other"), true))
            val first = engine.submitAnswer(id, "r", listOf(AnswerItem(0, text = "No")))
            val second = engine.submitAnswer(id, "other", listOf(AnswerItem(0, text = "Yes")))
            receive(RequestResolved(5u, "r", "answeredElsewhere", by = "Tablet"))
            receive(InboxSnapshot("epoch", 6u, emptyList()))
            assertEquals(2, engine.state.value.inbox.size)
            receive(AnswerAck(first, "r", "invalid"))
            assertEquals("Tablet", engine.state.value.history.single().by)
            assertEquals("other", engine.state.value.inbox.single().requestId)
            engine.discardSubmission(second)
            assertTrue(engine.state.value.inbox.isEmpty())
            assertTrue(store.outboxItems().isEmpty())
            assertEquals(2, engine.state.value.history.size)
            engine.shutdown()
        }
    }

    @Test
    fun newSubmissionsRetriesAndUploadsWaitForAnAuthoritativeSnapshot() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            ack()
            inbox()
            engine.openRequest(id, "r")
            engine.reconnect()
            ack()
            val upload = engine.stageUpload(id, "doc", "text/plain", byteArrayOf(4))
            val logical = engine.submitAnswer(id, "r", listOf(AnswerItem(0, text = "Proceed")))
            engine.retrySubmission(logical)
            receive(InboxSnapshot("wrong", 9u, emptyList()))
            receive(UploadAck(upload, 0u, "ok"))
            assertTrue(all<AnswerSubmit>().isEmpty())
            assertTrue(all<UploadBegin>().isEmpty())
            assertTrue(all<UploadChunk>().isEmpty())
            inbox()
            inbox()
            assertEquals(logical, all<AnswerSubmit>().single().clientMsgId)
            assertEquals(upload, all<UploadBegin>().single().uploadId)
            engine.shutdown()
        }
    }

    @Test
    fun cancellingQueuedStagingOrImmediateActivationPreventsTransferAndReplay() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            ack()
            inbox()
            engine.openRequest(id, "r")
            suspend fun stage() = engine.stageUpload(id, "doc", "text/plain", byteArrayOf(4))
            val queued = async(start = CoroutineStart.UNDISPATCHED) { stage() }
            queued.cancel()
            drain()
            assertTrue(engine.state.value.uploads.isEmpty())
            val staged = stage()
            engine.cancelUpload(id, staged)
            assertTrue(engine.state.value.uploads.isEmpty())
            assertTrue(engine.uploadBytes.isEmpty())
            engine.reconnect()
            ack()
            inbox()
            assertTrue(all<UploadBegin>().isEmpty())
            assertTrue(all<UploadChunk>().isEmpty())
            engine.shutdown()
        }
    }

    @Test
    fun oversizedSubmissionFailsWithoutBlockingLaterOutboxEntries() = runTest {
        with(Lab(this)) {
            setup(id)
            val large = AnswerSubmit("huge", "a", "send", listOf(AnswerItem(0, text = "x".repeat(MAX_PLAINTEXT_BYTES + 1))))
            store.saveOutbox(OutboxItem(id, large, NOW - 1))
            store.saveOutbox(OutboxItem(id, AnswerSubmit("good", "b", "send"), NOW))
            val engine = engine()
            val errors = mutableListOf<EngineEvent.Error>()
            backgroundScope.launch { engine.events.filterIsInstance<EngineEvent.Error>().collect { errors.add(it) } }
            startForeground(engine)
            ack()
            receive(InboxSnapshot("epoch", 1u, emptyList()))
            assertEquals("good", all<AnswerSubmit>().single().clientMsgId)
            assertNotNull(store.outboxItems().single { it.clientMsgId == "huge" }.failure)
            assertEquals(id, errors.single().macId)
            engine.shutdown()
        }
    }

    @Test
    fun previewAcceptsExplicitAndImplicitOriginalChunksAndCachesTheOriginal() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            ack()
            val bytes = byteArrayOf(1, 2, 3)
            for ((index, variant) in listOf(null, "original").withIndex()) {
                val assetId = "photo-$index"
                val read = async { engine.fetchAsset(id, assetId, "preview") }
                assertEquals("preview", all<AssetGet>().last().variant)
                receive(AssetChunk(assetId, 0u, 1u, 3u, sha256Hex(bytes), variant, encodeBase64Url(bytes)))
                assertTrue(read.isCompleted)
                assertArrayEquals(bytes, read.await())
                assertArrayEquals(bytes, store.asset(AssetKey(id, assetId)))
                assertNull(store.asset(AssetKey(id, assetId, "preview")))
            }
            engine.shutdown()
        }
    }

    @Test
    fun partialOriginalFallbackKeepsThePreviewTimeout() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            ack()
            val read = async { runCatching { engine.fetchAsset(id, "photo", "preview") }.exceptionOrNull() }
            drain()
            val bytes = ByteArray(ASSET_CHUNK_BYTES)
            val chunk = AssetChunk("photo", 0u, 2u, (bytes.size + 1).toULong(), variant = "original")
            receive(chunk, blob = bytes)
            assertFalse(read.isCompleted)
            advanceTimeBy(30_001)
            assertTrue(read.isCompleted)
            assertEquals("Download timed out", read.await()?.message)
            engine.shutdown()
        }
    }

    @Test
    fun chunkWindowPreviewHashFailureAndUploadResume() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            ack()
            inbox()
            engine.openRequest(id, "r")
            val data = ByteArray(ASSET_CHUNK_BYTES * 8 + 25) { (it % 251).toByte() }
            val hash = sha256Hex(data)
            val read = async { engine.fetchAsset(id, "asset") }
            assertEquals(AssetGet("asset", 0u, 8u), all<AssetGet>().single())
            for (i in listOf(1, 0, 2, 3, 4, 5, 6, 7, 8)) {
                if (i == 8) assertEquals(8uL, all<AssetGet>().last().from)
                val chunk = AssetChunk("asset", i.toULong(), 9u, data.size.toULong(), if (i == 0) hash else null)
                val bytes = data.copyOfRange(i * ASSET_CHUNK_BYTES, minOf(data.size, (i + 1) * ASSET_CHUNK_BYTES))
                receive(chunk, blob = bytes)
            }
            assertArrayEquals(data, read.await())
            assertArrayEquals(data, engine.fetchAsset(id, "asset"))
            assertEquals(2, all<AssetGet>().size)
            val preview = async { engine.fetchAsset(id, "photo", "preview") }
            drain()
            val small = byteArrayOf(1, 2, 3)
            receive(AssetChunk("photo", 0u, 1u, 3u, sha256Hex(small), "preview", encodeBase64Url(small)))
            assertArrayEquals(small, preview.await())
            val corrupt = async { runCatching { engine.fetchAsset(id, "photo") }.exceptionOrNull() }
            drain()
            receive(AssetChunk("photo", 0u, 1u, 3u, hash, data = encodeBase64Url(small)))
            assertTrue(corrupt.await() is IOException)
            assertNull(store.asset(AssetKey(id, "photo")))
            val upload = engine.stageUpload(id, "test.bin", "application/octet-stream", data)
            val begin = all<UploadBegin>().single()
            assertEquals("r", begin.scope.requestId)
            assertEquals(hash, begin.sha256)
            receive(UploadAck(upload, 0u, "ok"))
            assertEquals(4, all<UploadChunk>().size)
            engine.reconnect()
            ack()
            assertEquals(1, all<UploadBegin>().size)
            inbox()
            assertEquals(listOf(begin, begin), all<UploadBegin>())
            receive(UploadAck(upload, 3u, "ok"))
            assertEquals(3uL, all<UploadChunk>().last().index)
            receive(UploadAck(upload, 4u, "ok"))
            receive(UploadAck(upload, 8u, "ok"))
            receive(UploadAck(upload, 9u, "complete"))
            val uploaded = sent().filterIsInstance<OpenedMessage.Blob>().associateBy { (WireCodec.decode(it.head) as UploadChunk).index }
            assertArrayEquals(data, uploaded.toSortedMap().values.fold(byteArrayOf()) { acc, block -> acc + block.bytes })
            assertTrue(engine.state.value.uploads.getValue(upload).complete)
            engine.shutdown()
        }
    }

    @Test
    fun reminderAndClearReturnWireIdsAndConsumptionClearsState() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            ack()
            engine.selectTodoSource(TodoSource.ICloud)
            receive(TodoProjects(1u, "icloud", emptyList()))
            val reminder = engine.setTodoReminderOnly("p", "t", false)
            assertEquals(TodoOperation(reminder, "p", "remind", "t", on = false), all<TodoOperation>().single())
            val clear = engine.clearInterject(id, "a")
            assertEquals(InterjectClear(clear, "a"), all<InterjectClear>().single())
            val consumed = mutableListOf<EngineEvent.InterjectConsumed>()
            backgroundScope.launch(start = CoroutineStart.UNDISPATCHED) {
                engine.events.filterIsInstance<EngineEvent.InterjectConsumed>().collect { consumed.add(it) }
            }
            receive(InterjectState("a", 0u, clientMsgId = clear))
            assertEquals(clear, engine.state.value.interjects[AgentKey(id, "a")]?.clientMsgId)
            receive(InterjectConsumed("a"))
            assertTrue(engine.state.value.interjects.isEmpty())
            assertEquals(listOf(EngineEvent.InterjectConsumed(id, "a")), consumed)
            engine.shutdown()
        }
    }

    @Test
    fun smallerTodoSignaturesRefreshMacAndCloudViewsAndReevaluateRouting() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            ack()
            engine.selectTodoSource(TodoSource.ICloud)
            receive(TodoProjects(100u, "icloud", emptyList()))
            val list = ProjectTodos("p", true, 99u, "Before", true, emptyList(), 0u, emptyList(), 0u)
            receive(list)
            assertEquals(id, engine.state.value.selectedTodos.proxyMacId)
            receive(TodoProjects(2u, "local", emptyList()))
            assertNull(engine.state.value.selectedTodos.proxyMacId)
            assertEquals(2uL, engine.state.value.todos.getValue(TodoSource.Mac(id)).projects?.rev)
            receive(TodoProjects(1u, "icloud", emptyList()))
            receive(list.copy(rev = 3u, name = "After"))
            val cloud = engine.state.value.selectedTodos
            assertEquals(id, cloud.proxyMacId)
            assertEquals(1uL, cloud.projects?.rev)
            assertEquals("After", cloud.lists.getValue("p").name)
            engine.shutdown()
        }
    }

    @Test
    fun iCloudRoutesOnlyViaOnlineSyncingMacsAndFailsOver() = runTest {
        with(Lab(this)) {
            val other = randomDeviceId()
            setup(id, other)
            val engine = engine()
            startForeground(engine)
            ack()
            ack(other)
            engine.selectTodoSource(TodoSource.ICloud)
            receive(TodoProjects(1u, "icloud", emptyList()))
            receive(TodoProjects(1u, "local", emptyList()), other)
            assertEquals(id, engine.state.value.selectedTodos.proxyMacId)
            receive(TodoProjects(2u, "icloud", emptyList()), other)
            engine.addTodo("p", "Write spec")
            assertEquals("Write spec", all<TodoOperation>().single().text)
            mac.publish(topicPresence(USER, id), WireCodec.json.encodeToString(Presence(0, NOW / 1000, "mac")).encodeToByteArray(), true)
            drain()
            assertEquals(other, engine.state.value.selectedTodos.proxyMacId)
            engine.completeTodo("p", "t")
            assertEquals("complete", all<TodoOperation>(other).single().op)
            assertTrue(all<TodoWatch>(other).last().on)
            assertEquals(1, clients.size)
            engine.shutdown()
        }
    }

    @Test
    fun leanWatchResolvesEarlierWordsAndEpochChangeStartsFreshHandshake() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            ack()
            engine.openWatch(id, "a")
            val words = buildJsonObject {
                put("kind", "thinking")
                put("revision", "r1")
                put("text", "Checking the code")
            }
            val reference = JsonObject(words - "text" + ("same" to JsonPrimitive(true)))
            receive(WatchFrame("a", 1u, JsonObject(mapOf("latestText" to words))))
            receive(WatchFrame("a", 2u, JsonObject(mapOf("latestText" to reference))))
            val latest = engine.state.value.watches.values.single().frame!!
            assertEquals(words, latest.frame.jsonObject["latestText"])
            mac.publish(topicPresence(USER, id), WireCodec.json.encodeToString(
                Presence(1, NOW / 1000, "mac", e = "next")
            ).encodeToByteArray(), true)
            assertEquals(2, all<Hello>().size)
            ack(epoch = "next")
            assertTrue(engine.state.value.watches.values.single().active)
            assertNull(engine.state.value.watches.values.single().frame)
            engine.shutdown()
        }
    }

    @Test
    fun batchAckKeepsFailedNotesRetryableAndResyncsAcrossGaps() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            ack()
            inbox()
            val view = engine.state.value.inbox.single().view!!
            val note = view.ask!!.copy(isNote = true)
            receive(RequestNew(4u, view.copy(id = "n1", ask = note), true))
            receive(RequestNew(5u, view.copy(id = "n2", ask = note), true))
            val batch = engine.ackNotesBatch(id, listOf("n1", "n2"))
            receive(NoteAckBatchAck(batch, listOf(
                NoteAckBatchItem("n1", "accepted"), NoteAckBatchItem("n2", "invalid", "Reopen note"),
            ), rev = 8u))
            assertEquals(Resync("inbox"), all<Resync>().single())
            assertNull(engine.state.value.request(id, "n1"))
            assertNotNull(engine.state.value.request(id, "n2"))
            val retry = store.outboxItems().single()
            assertEquals("Reopen note", retry.failure)
            engine.retrySubmission(retry.clientMsgId)
            assertEquals("n2", all<AnswerSubmit>().single().requestId)
            engine.shutdown()
        }
    }

    @Test
    fun staleMessagesDuplicatesAndHistoryAfterExitAreIgnored() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            ack()
            inbox()
            receive(MarksState(1u, emptyList()), mid = "repeat")
            receive(MarksState(2u, emptyList()), mid = "repeat")
            receive(MarksState(3u, emptyList()), ts = NOW + CLOCK_SKEW_MS + 1)
            assertEquals(1uL, engine.state.value.macs.getValue(id).marksRev)
            engine.openRequest(id, "r")
            engine.fetchSessionHistory(id, "codex:a")
            val get = all<SessionHistoryGet>().single()
            assertEquals(8, get.limit)
            val page = SessionHistory(get.reqId, get.agentKey, emptyList(), true, listOf(SessionTitleChange(NOW, "Former", "user")))
            receive(page)
            assertEquals(page, engine.state.value.sessionHistory.values.single().single())
            engine.fetchSessionHistory(id, "codex:a")
            engine.closeRequest()
            receive(page.copy(reqId = all<SessionHistoryGet>().last().reqId))
            assertTrue(engine.state.value.sessionHistory.isEmpty())
            assertEquals("Former", engine.state.value.titleTimelines.single().changes.single().title)
            engine.clearLocalHistory()
            assertTrue(store.titleTimelines().isEmpty())
            engine.shutdown()
        }
    }

    @Test
    fun fetchHistoryExchangeRequestsDirectRecordAndFailsCleanlyOnDisconnect() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            ack(caps = CAPS.copy(inlineAssets = true, messageRefs = true, agentRefs = true))
            val deferred = async { engine.fetchHistoryExchange(id, "req-hist-1") }
            drain()
            val get = all<HistoryExchangeGet>().single()
            assertEquals("req-hist-1", get.id)
            assertTrue(get.inlineAssets)
            assertTrue(get.refs)
            assertTrue(get.agentRefs)

            engine.fetchSessionHistory(id, "codex:abcd1234")
            val sessionGet = all<SessionHistoryGet>().single()
            assertTrue(sessionGet.refs)
            assertTrue(sessionGet.agentRefs)
            engine.fetchSessionTitleHistory(id, "codex:abcd1234")
            assertFalse(all<SessionHistoryGet>().last().agentRefs)
            val picture = AssetRef("hist:req-hist-1:0", "shot.png", 12u, "image/png", isImage = true)
            val exchange = SessionExchange("req-hist-1", NOW, "phone", "Earlier question", emptyList(), pictures = listOf(picture))
            receive(HistoryExchange(get.reqId, "req-hist-1", exchange))
            assertEquals(exchange, deferred.await())
            assertEquals(exchange, engine.state.value.historyExchanges[RequestKey(id, "req-hist-1")])

            val failing = async { runCatching { engine.fetchHistoryExchange(id, "req-hist-2") } }
            drain()
            engine.post { engine.peerOffline(id) }
            drain()
            assertTrue(failing.await().isFailure)
            engine.shutdown()
        }
    }

    @Test
    fun revivedEndedAgentReopensWatchAndAcceptsResetSequence() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            ack()
            val endedAgent = AgentView(
                key = "cursor:e1",
                kind = "cursor",
                kindLabel = "Cursor",
                sessionId = "e1",
                title = "Ended chat",
                project = ProjectRef("/Users/me/SampleApp", "SampleApp"),
                state = "ended",
                startedAt = NOW - 60_000,
                lastActivityAt = NOW - 10_000,
                activeElapsedSecs = 12uL,
                turnSteps = 2uL,
                canInterject = CanInterject(ok = true),
                followed = false,
            )
            receive(AgentsSnapshot("epoch", 1u, listOf(endedAgent)))
            engine.openWatch(id, "cursor:e1")
            drain()
            assertEquals(1, all<WatchOpen>().size)
            val oldWords = buildJsonObject {
                put("kind", "assistant")
                put("revision", "r1")
                put("text", "Old ended output")
            }
            receive(WatchFrame("cursor:e1", 5u, JsonObject(mapOf("latestText" to oldWords))))
            receive(WatchClosed("cursor:e1", "ended"))
            val closed = engine.state.value.watches.getValue(AgentKey(id, "cursor:e1"))
            assertFalse(closed.active)
            assertEquals("ended", closed.reason)

            // Reviving the ended session reopens Live Watch and resets frame sequence tracking.
            receive(AgentsDelta(2u, upsert = listOf(endedAgent.copy(state = "working"))))
            assertEquals(2, all<WatchOpen>().size)
            val reopened = engine.state.value.watches.getValue(AgentKey(id, "cursor:e1"))
            assertTrue(reopened.active)
            assertNull(reopened.reason)
            assertNull(reopened.frame)

            val freshWords = buildJsonObject {
                put("kind", "assistant")
                put("revision", "r1")
                put("text", "Fresh revived output")
            }
            receive(WatchFrame("cursor:e1", 1u, JsonObject(mapOf("latestText" to freshWords))))
            val live = engine.state.value.watches.getValue(AgentKey(id, "cursor:e1")).frame
            assertNotNull(live)
            assertEquals(1uL, live!!.seq)
            assertEquals(freshWords, live.frame.jsonObject["latestText"])

            // Non-ended watch closures (e.g. concurrency limit) must not auto-reopen on state deltas.
            receive(WatchClosed("cursor:e1", "limit"))
            receive(AgentsDelta(3u, upsert = listOf(endedAgent.copy(state = "idle"))))
            assertEquals(2, all<WatchOpen>().size)
            assertEquals("limit", engine.state.value.watches.getValue(AgentKey(id, "cursor:e1")).reason)
            engine.shutdown()
        }
    }

    private val frontend = MarkEntry("claude:s1", "F", "blue", 1792900000000uL, "前端")
    private val rocket = MarkEntry("codex:s2", "i:rocket", "teal", 1792900005000uL)

    private fun Lab.assertMarks(engine: PhoneEngine, rev: ULong?, entries: List<MarkEntry>?) {
        val peer = engine.state.value.macs.getValue(id)
        assertEquals(entries.orEmpty().associateBy { it.key }, peer.marks)
        assertEquals(rev, peer.marksRev)
        assertEquals(entries, store.meta(id).marksSnapshot)
        assertEquals(rev, store.meta(id).marksRev)
    }

    private suspend fun Lab.reconnect(epoch: String, caps: Caps = CAPS) {
        val before = all<Hello>().size
        mac.publish(topicPresence(USER, id), WireCodec.json.encodeToString(
            Presence(1, NOW / 1000, "mac", e = epoch)
        ).encodeToByteArray(), true)
        assertEquals(before + 1, all<Hello>().size)
        ack(epoch = epoch, caps = caps)
    }

    @Test
    fun marksReplaceTheWholeTableOnlyOnNewerRevisions() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            ack()
            val table = listOf(frontend, rocket)
            receive(MarksState(7u, table))
            assertMarks(engine, 7u, table)
            for (rev in listOf(7uL, 6uL)) {
                receive(MarksState(rev, emptyList()))
                assertMarks(engine, 7u, table)
            }
            receive(MarksState(8u, listOf(rocket)))
            assertMarks(engine, 8u, listOf(rocket))
            receive(MarksState(9u, emptyList()))
            assertMarks(engine, 9u, emptyList())
            engine.shutdown()
        }
    }

    @Test
    fun restoredMarksAreVisibleBeforeHelloAndClearedByRevisionZero() = runTest {
        with(Lab(this)) {
            setup(id)
            val first = engine()
            startForeground(first)
            ack()
            receive(MarksState(7u, listOf(frontend)))
            first.shutdown()
            val second = engine()
            startForeground(second)
            assertMarks(second, 7u, listOf(frontend))
            ack()
            receive(MarksState(0u, emptyList()))
            assertMarks(second, 0u, emptyList())
            second.shutdown()
        }
    }

    @Test
    fun newEpochResetsOnlyTheMarksRevision() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            ack()
            receive(MarksState(7u, listOf(frontend)))
            assertMarks(engine, 7u, listOf(frontend))
            reconnect("restarted")
            assertMarks(engine, null, listOf(frontend))
            receive(MarksState(0u, listOf(rocket)))
            assertMarks(engine, 0u, listOf(rocket))
            receive(MarksState(0u, emptyList()))
            assertMarks(engine, 0u, listOf(rocket))
            engine.shutdown()
        }
    }

    @Test
    fun losingMarksCapabilityDropsCacheAndRejectsBothEdits() = runTest {
        with(Lab(this)) {
            setup(id)
            val engine = engine()
            startForeground(engine)
            ack()
            receive(MarksState(7u, listOf(frontend)))
            assertMarks(engine, 7u, listOf(frontend))
            reconnect("downgraded", CAPS.copy(sessionMarks = false))
            receive(InboxSnapshot("downgraded", 1u, emptyList()))
            assertTrue(engine.state.value.macs.getValue(id).fullSynced)
            assertMarks(engine, null, null)
            receive(MarksState(1u, listOf(rocket)))
            assertMarks(engine, null, null)
            assertTrue(runCatching { engine.editSessionMark(id, frontend.key, null) }.isFailure)
            assertTrue(runCatching { engine.editSessionTitle(id, frontend.key, "Release plan") }.isFailure)
            assertTrue(store.outboxItems().isEmpty() && engine.state.value.outbox.isEmpty())
            assertTrue(all<SessionEdit>().isEmpty())
            engine.shutdown()
        }
    }
}
