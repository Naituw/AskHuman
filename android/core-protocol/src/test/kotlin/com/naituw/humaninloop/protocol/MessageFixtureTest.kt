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
}
