package com.naituw.humaninloop.markdown

import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DynamicTest.dynamicTest
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestFactory

class AgentRefsFixtureTest {
    private val data = fixture("wire-v1/agent_refs").jsonObject

    @TestFactory
    fun hrefs() = data.getValue("hrefs").jsonArray.map { element ->
        val case = element.jsonObject
        dynamicTest(case.string("why")) {
            val parsed = AgentRefs.parseHref(case.string("href"))
            val expectedKey = case.getValue("key").jsonPrimitive.contentOrNull
            if (expectedKey == null) {
                assertNull(parsed)
            } else {
                assertNotNull(parsed)
                assertEquals(case.string("kind"), parsed!!.kind)
                assertEquals(case.string("id"), parsed.id)
                assertEquals(expectedKey, parsed.key)
            }
        }
    }

    @TestFactory
    fun shortIds() = data.getValue("shortIds").jsonArray.map { element ->
        val case = element.jsonObject
        dynamicTest(case.string("why")) {
            val id = case.string("id")
            val peers = case.getValue("peers").jsonArray.map { it.jsonPrimitive.content }
            assertEquals(case.string("short"), AgentRefs.shortId(id, peers))
        }
    }

    @TestFactory
    fun labels() = data.getValue("labels").jsonArray.mapIndexed { index, element ->
        val case = element.jsonObject
        dynamicTest("Label $index") {
            val text = case.string("text")
            val expected = case.string("label")
            assertEquals(expected, AgentRefs.labelFor(text))
            val link = AgentRefs.link("codex", "abcd1234", text)
            assertEquals("[$expected](askhuman://agent/codex:abcd1234)", link)
            assertEquals(
                AgentRefs.Found(expected, AgentRefs.Target("codex", "abcd1234"), link.indices),
                AgentRefs.find(link).single(),
            )
        }
    }

    @TestFactory
    fun flatten() = data.getValue("flatten").jsonArray.map { element ->
        val case = element.jsonObject
        dynamicTest(case.string("why")) {
            val titles = case.getValue("titles").jsonObject.mapValues { (_, v) -> v.jsonPrimitive.content }
            assertEquals(case.string("plain"), AgentRefs.flatten(case.string("text"), titles))
        }
    }

    @TestFactory
    fun targets() = data.getValue("targets").jsonArray.map { element ->
        val case = element.jsonObject
        dynamicTest(case.string("why")) {
            val expected = case.getValue("target").jsonPrimitive.contentOrNull
            assertEquals(expected, AgentRefs.targetOfReference(case.string("raw")))
        }
    }

    @Test
    fun rejectsUnicodeCaseFoldingAndControlCharacters() {
        assertNull(AgentRefs.parseHref("as\u212Ahuman://agent/codex:abcd1234"))
        assertNull(AgentRefs.parseHref("askhuman://agent/gro\u212A:abcd1234"))
        assertNull(AgentRefs.parseKey("gro\u212A:abcd1234"))
        assertNull(AgentRefs.parseHref("askhuman://agent/codex:abcd\u0007"))
        assertNull(AgentRefs.parseKey("codex:abcd\u0007"))
        assertFalse(AgentRefs.isValidId("abcd\u0007"))
        assertNull(AgentRefs.tryLink("unknown", "abcd1234", "Title"))
        assertNull(AgentRefs.tryLink("codex", "dev:1234", "Title"))
        assertEquals("[Title](askhuman://agent/codex:abcd1234)", AgentRefs.tryLink("Codex", "abcd1234", "Title"))
    }

    @Test
    fun scannerRespectsEscapedNewlinesUtf8BoundariesAndCodeContexts() {
        val multiline = "[line one\\\nline two](askhuman://agent/codex:abcd1234)"
        assertTrue(AgentRefs.find(multiline).isEmpty())

        val utf8Text = "前\\中 [ok](askhuman://agent/codex:abcd1234) 和 [\\文](askhuman://agent/codex:1234)"
        val found = AgentRefs.find(utf8Text)
        assertEquals(2, found.size)
        assertEquals("ok", found[0].label)
        assertEquals("\\文", found[1].label)

        val emoji = "😀".repeat(30)
        assertEquals("$emoji…", AgentRefs.labelFor("$emoji next"))
        assertEquals(1, AgentRefs.find("[${"😀".repeat(125)}](askhuman://agent/codex:abcd)").size)
        assertTrue(AgentRefs.find("[${"😀".repeat(126)}](askhuman://agent/codex:abcd)").isEmpty())

        val ref = AgentRefs.link("codex", "abcd1234", "one")
        val fenced = "\\$ref ``x`$ref``\n  ~~~~txt\n~~~\n$ref\n~~~~~\n$ref\n```\n$ref"
        assertEquals(1, AgentRefs.find(fenced).size)
        assertEquals(1, AgentRefs.find("unclosed ` $ref").size)
    }
}
