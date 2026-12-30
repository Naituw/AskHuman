package com.naituw.humaninloop.protocol

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DynamicTest.dynamicTest
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestFactory
import java.io.File

internal fun fixture(path: String): JsonObject =
    Json.parseToJsonElement(File(System.getProperty("askhuman.fixtures.dir"), path).readText()).jsonObject

internal fun JsonObject.string(key: String) = getValue(key).jsonPrimitive.content
internal fun JsonObject.int(key: String) = getValue(key).jsonPrimitive.int
internal fun JsonObject.cases(key: String) = getValue(key).jsonArray.map { it.jsonObject }

class MessageFixtureTest {
    private val root = fixture("wire-v1/messages.json")
    private val samples = root.cases("samples")
    private val traffic = root.cases("trafficUsageSamples")

    @Test
    fun registryCoversTheCatalog() {
        assertEquals(PROTO_VERSION, root.int("version"))
        assertTrue(samples.size >= 245)
        assertEquals(96, WireCodec.registeredTypes.size)
        assertEquals(WireCodec.registeredTypes, samples.map { it.string("type") }.toSet())
        assertEquals(3, traffic.size)
    }

    @TestFactory
    fun typedMessages() = samples.mapIndexed { index, sample ->
        val type = sample.string("type")
        val name = sample["name"]?.jsonPrimitive?.content ?: index.toString()
        dynamicTest("$type $name") {
            val body = sample.getValue("body")
            val msg = WireCodec.decode(type, body)
            assertEquals(type, WireCodec.typeOf(msg))
            assertEquals(body, WireCodec.encode(msg))
            if (msg is PushDeliver) assertEquals(msg.eventId, msg.payload.eid)
        }
    }

    @TestFactory
    fun trafficUsage() = traffic.map { sample ->
        val name = sample.string("name")
        dynamicTest(name) {
            val body = sample.getValue("body")
            val msg = WireCodec.decode(sample.string("type"), body) as TrafficUsage
            assertEquals(name != "update", msg.want)
            assertEquals(name == "request", msg.records.isEmpty())
            assertEquals(WireType.TRAFFIC_USAGE, WireCodec.typeOf(msg))
            assertEquals(body, WireCodec.encode(msg))
        }
    }

    @Test
    fun agentQuiescenceRoundTrips() {
        val snapshots = samples.filter { it.string("type") == WireType.AGENTS_SNAPSHOT }
        val legacy = snapshots.single { "name" !in it }.getValue("body")
        val original = WireCodec.decode(WireType.AGENTS_SNAPSHOT, legacy) as AgentsSnapshot
        assertTrue(original.agents.all { it.quiescence == null })

        val body = snapshots.single { it["name"]?.jsonPrimitive?.content == "supervising-quiescence" }.getValue("body")
        val snapshot = WireCodec.decode(WireType.AGENTS_SNAPSHOT, body) as AgentsSnapshot
        assertEquals("waitingChildren", snapshot.agents.single { it.sessionId == "lead" }.quiescence)
        assertEquals("parkedOnBackground", snapshot.agents.single { it.sessionId == "bg" }.quiescence)
        assertEquals(body, WireCodec.encode(snapshot))
    }

    @Test
    fun worktreeAgentRoundTrips() {
        val value = root.getValue("worktreeAgent")
        val child = WireCodec.json.decodeFromJsonElement<AgentView>(value)
        assertEquals("/work/SampleApp/tests", child.cwd)
        assertTrue(child.spawnedByCollab)
        assertEquals(value, WireCodec.json.encodeToJsonElement(child))
    }

    @Test
    fun probePlainRoundTripsThroughRelayAndJson() {
        val value = root.getValue("probePlain")
        val probe = WireCodec.json.decodeFromJsonElement<PushPlain>(value)
        assertEquals("probe", probe.k)
        assertEquals("probe-1", probe.text)
        assertEquals(16, decodeBase64Url(requireNotNull(probe.eid)).size)
        assertEquals(value, WireCodec.json.encodeToJsonElement(probe))
        val key = ByteArray(KEY_BYTES)
        val sealed = sealPush(key, randomDeviceId(), KID_PAIR, probe)
        assertEquals(probe, openPush(key, sealed))
        val relay = Json.parseToJsonElement(sealed.decodeToString()).jsonObject
        val forwarded = JsonObject(relay - "v").toString().encodeToByteArray()
        assertEquals(probe, openPush(key, parsePushFrame(forwarded)))
        assertThrows(IllegalArgumentException::class.java) { parseFrame(forwarded) }
    }

    @TestFactory
    fun pageOrder() = listOf("sequence", "legacy").map { mode ->
        dynamicTest(mode) {
            val views = samples.filter { it["name"]?.jsonPrimitive?.content?.startsWith("page-order-") == true }
                .map { (WireCodec.decode(it.string("type"), it.getValue("body")) as RequestFull).request }
                .filter { mode == "legacy" || it.sequence != null }
            val sorted = views.reversed().inPageOrder()
            val question = sorted.single { it.ask?.isNote == false }
            val split = sorted.indexOf(question) + 1
            val pages = listOf(sorted.take(split), sorted.drop(split)).map { page -> page.map { it.id } }
            assertEquals(root.getValue("pageOrder").jsonObject.getValue(mode), Json.encodeToJsonElement(pages))
        }
    }

    @Test
    fun absentDefaultsAndUnknownFields() {
        val source = Json.parseToJsonElement(
            """{"nonce":"n","proto":1,"appVer":"1","deviceName":"test","future":{},"bgMqttPush":false}""",
        )
        val hello = WireCodec.decode(WireType.HELLO, source) as Hello
        assertEquals(Hello(nonce = "n", appVer = "1", deviceName = "test"), hello)
        assertFalse(hello.deferSync || hello.bgMqttPush)
        assertEquals(JsonObject(source.jsonObject - "future" - "bgMqttPush"), WireCodec.encode(hello))
        val presence = WireCodec.json.decodeFromString<Presence>("""{"o":1,"t":100,"r":"phone"}""")
        assertEquals(0, WireCodec.json.encodeToJsonElement(presence).jsonObject.int("fg"))
        val defaults = WireCodec.decode(WireType.AGENTS_DELTA, Json.parseToJsonElement("""{"rev":1}"""))
        assertEquals(Json.parseToJsonElement("""{"rev":1,"upsert":[],"remove":[]}"""), WireCodec.encode(defaults))
    }

    @Test
    fun plaintextUsesTypedBodyAndUnsignedCounters() {
        val msg = PushProbeAck("probe", ULong.MAX_VALUE)
        val plain = WireCodec.plain(msg, 123, "msg")
        val bytes = WireCodec.json.encodeToString(plain)
        val decoded = WireCodec.json.decodeFromString<PlainMessage<JsonElement>>(bytes)
        assertEquals(plain, decoded)
        assertEquals(msg, WireCodec.decode(decoded))
        assertEquals(setOf("i", "t", "ts", "b"), Json.parseToJsonElement(bytes).jsonObject.keys)
    }

    @Test
    fun rejectsUnknownTypesAndMalformedBodies() {
        val empty = JsonObject(emptyMap())
        assertThrows(IllegalArgumentException::class.java) { WireCodec.decode("nope", empty) }
        assertThrows(IllegalArgumentException::class.java) { WireCodec.decode(WireType.ANSWER_ACK, empty) }
        assertThrows(IllegalArgumentException::class.java) {
            WireCodec.decode(WireType.PING, Json.parseToJsonElement("""{"t":"x"}"""))
        }
    }

    @Test
    fun confirmDetailKeepsDistinctSummaryAndDeduplicatesExactBodyMatch() {
        val command = ConfirmDetailView("  Run unit tests  ", "```sh\ncargo test\n```\n")
        assertEquals("Run unit tests", command.distinctSummary)
        assertEquals("```sh\ncargo test\n```", command.trimmedBody)

        val summaryOnly = ConfirmDetailView("Trust this workspace", " \n ")
        assertEquals("Trust this workspace", summaryOnly.distinctSummary)
        assertEquals("", summaryOnly.trimmedBody)

        val duplicate = ConfirmDetailView("All tests passed. ", "\nAll tests passed.")
        assertEquals(null, duplicate.distinctSummary)
        assertEquals("All tests passed.", duplicate.trimmedBody)

        val blankSummary = ConfirmDetailView("   \n", "```sh\nls\n```")
        assertEquals(null, blankSummary.distinctSummary)
        assertEquals("```sh\nls\n```", blankSummary.trimmedBody)
    }

    @Test
    fun agentRefsCapabilitiesAndRefViewRoundTripAdditively() {
        val legacyHello = Json.parseToJsonElement(
            """{"nonce":"n","proto":1,"appVer":"1","deviceName":"phone"}""",
        )
        val decodedLegacyHello = WireCodec.decode(WireType.HELLO, legacyHello) as Hello
        assertFalse(decodedLegacyHello.agentRefs)
        assertFalse("agentRefs" in WireCodec.encode(decodedLegacyHello).jsonObject)

        val agentHello = decodedLegacyHello.copy(agentRefs = true)
        val encodedHello = WireCodec.encode(agentHello)
        assertEquals(true, encodedHello.jsonObject["agentRefs"]?.jsonPrimitive?.content?.toBooleanStrict())
        assertEquals(agentHello, WireCodec.decode(WireType.HELLO, encodedHello))

        val legacyCaps = Json.parseToJsonElement("""{"newTask":true,"interject":true,"watch":true}""")
        val decodedLegacyCaps = WireCodec.json.decodeFromJsonElement<Caps>(legacyCaps)
        assertFalse(decodedLegacyCaps.agentRefs)
        assertFalse("agentRefs" in WireCodec.json.encodeToJsonElement(decodedLegacyCaps).jsonObject)

        val agentCaps = decodedLegacyCaps.copy(agentRefs = true)
        val encodedCaps = WireCodec.json.encodeToJsonElement(agentCaps)
        assertEquals(true, encodedCaps.jsonObject["agentRefs"]?.jsonPrimitive?.content?.toBooleanStrict())
        assertEquals(agentCaps, WireCodec.json.decodeFromJsonElement<Caps>(encodedCaps))

        val sessionGet = SessionHistoryGet("r1", "codex:abcd1234", 100L, 8, refs = true, agentRefs = true)
        val encodedSessionGet = WireCodec.encode(sessionGet)
        assertEquals(true, encodedSessionGet.jsonObject["agentRefs"]?.jsonPrimitive?.content?.toBooleanStrict())
        assertEquals(sessionGet, WireCodec.decode(WireType.HISTORY_SESSION_GET, encodedSessionGet))
        assertFalse("agentRefs" in WireCodec.encode(sessionGet.copy(agentRefs = false)).jsonObject)

        val exchangeGet = HistoryExchangeGet("r2", "ex-1", refs = true, agentRefs = true)
        val encodedExchangeGet = WireCodec.encode(exchangeGet)
        assertEquals(true, encodedExchangeGet.jsonObject["agentRefs"]?.jsonPrimitive?.content?.toBooleanStrict())
        assertEquals(exchangeGet, WireCodec.decode(WireType.HISTORY_EXCHANGE_GET, encodedExchangeGet))
        assertFalse("agentRefs" in WireCodec.encode(exchangeGet.copy(agentRefs = false)).jsonObject)

        // Todo RefView omits every agent-only field on the wire.
        val todoJson = Json.parseToJsonElement("""{"kind":"todo","id":"t1","state":"pending","project":"p1"}""")
        val todoRef = WireCodec.json.decodeFromJsonElement<RefView>(todoJson)
        assertEquals(RefView("todo", "t1", "pending", project = "p1"), todoRef)
        assertEquals(todoJson, WireCodec.json.encodeToJsonElement(todoRef))

        // Agent RefView normal round-trip (omitting project and false ambiguous).
        val agentJson = Json.parseToJsonElement(
            """{"kind":"agent","id":"codex:0195a1b2-3c4d-7e8f","state":"working","resolvedId":"codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b","agentKind":"codex","title":"Fix login test"}""",
        )
        val agentRef = WireCodec.json.decodeFromJsonElement<RefView>(agentJson)
        assertFalse(agentRef.ambiguous)
        assertEquals(
            RefView(
                kind = "agent",
                id = "codex:0195a1b2-3c4d-7e8f",
                state = "working",
                resolvedId = "codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
                agentKind = "codex",
                title = "Fix login test",
                ambiguous = false,
            ),
            agentRef,
        )
        assertEquals(agentJson, WireCodec.json.encodeToJsonElement(agentRef))
        // Explicit "ambiguous": false decodes to false and omits the default on wire re-encode.
        val explicitFalseJson = Json.parseToJsonElement(
            """{"kind":"agent","id":"codex:0195a1b2-3c4d-7e8f","state":"working","resolvedId":"codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b","agentKind":"codex","title":"Fix login test","ambiguous":false}""",
        )
        assertEquals(agentRef, WireCodec.json.decodeFromJsonElement<RefView>(explicitFalseJson))
        assertEquals(agentJson, WireCodec.json.encodeToJsonElement(WireCodec.json.decodeFromJsonElement<RefView>(explicitFalseJson)))

        // Local-store JSON (encodeDefaults = true) persists boolean false, never null.
        val storeJson = Json { ignoreUnknownKeys = true; encodeDefaults = true }
        val persisted = storeJson.encodeToJsonElement(agentRef).jsonObject
        assertEquals("false", persisted["ambiguous"]?.jsonPrimitive?.content)
        assertEquals(agentRef, storeJson.decodeFromJsonElement<RefView>(persisted))

        // Agent RefView ambiguous round-trip (omitting resolvedId and title).
        val ambiguousJson = Json.parseToJsonElement(
            """{"kind":"agent","id":"claude:abcd","state":"gone","agentKind":"claude","ambiguous":true}""",
        )
        val ambiguousRef = WireCodec.json.decodeFromJsonElement<RefView>(ambiguousJson)
        assertEquals(
            RefView(
                kind = "agent",
                id = "claude:abcd",
                state = "gone",
                agentKind = "claude",
                ambiguous = true,
            ),
            ambiguousRef,
        )
        assertEquals(ambiguousJson, WireCodec.json.encodeToJsonElement(ambiguousRef))

        // Minimal RefView with omitted optional fields decodes cleanly.
        val minimalJson = Json.parseToJsonElement("""{"kind":"agent","id":"pi:1234","state":"gone"}""")
        val minimalRef = WireCodec.json.decodeFromJsonElement<RefView>(minimalJson)
        assertEquals(RefView("agent", "pi:1234", "gone"), minimalRef)
        assertEquals(minimalJson, WireCodec.json.encodeToJsonElement(minimalRef))
    }
}
