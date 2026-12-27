package com.naituw.humaninloop.markdown

import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DynamicTest.dynamicTest
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestFactory

class TodoRefsFixtureTest {
    private val data = fixture("wire-v1/todo_refs").jsonObject

    @TestFactory
    fun hrefs() = data.getValue("hrefs").jsonArray.map {
        val case = it.jsonObject
        dynamicTest(case.string("why")) {
            val id = case.getValue("id").jsonPrimitive.contentOrNull
            assertEquals(id, TodoRefs.idOfHref(case.string("href")))
        }
    }

    @TestFactory
    fun labels() = data.getValue("labels").jsonArray.mapIndexed { index, element ->
        val case = element.jsonObject
        dynamicTest("Label $index") {
            val label = case.string("label")
            assertEquals(label, TodoRefs.labelFor(case.string("text")))
            val link = TodoRefs.link(case.string("text"), "a_1")
            assertEquals("[$label](askhuman://todo/a_1)", link)
            assertEquals(TodoRefs.Found(label, "a_1", link.indices), TodoRefs.find(link).single())
        }
    }

    @TestFactory
    fun flatten() = data.getValue("flatten").jsonArray.map {
        val case = it.jsonObject
        dynamicTest(case.string("why")) {
            assertEquals(case.string("plain"), TodoRefs.flatten(case.string("text")))
        }
    }

    @Test
    fun referencesUseOriginalStringOffsetsAndUnescapeOnlyPunctuation() {
        val link = """[a\*b\c]( ASKHUMAN://TODO/A-2 )"""
        val text = "😀 $link plus"
        val ref = TodoRefs.find(text).single()
        assertEquals(link, text.substring(ref.range))
        assertEquals("""a*b\c""", ref.label)
        assertEquals("A-2", TodoRefs.idOfReference(link))
        assertNull(TodoRefs.idOfReference(text))
        assertNull(TodoRefs.idOfReference("A-2"))
        assertNull(TodoRefs.idOfHref("asKhuman://todo/x"))
    }

    @Test
    fun labelsCountScalarsButTheScannerLimitsUtf8Bytes() {
        val emoji = "😀".repeat(30)
        assertEquals("$emoji…", TodoRefs.labelFor("$emoji next"))
        assertEquals(1, TodoRefs.find("[${"😀".repeat(125)}](askhuman://todo/a)").size)
        assertTrue(TodoRefs.find("[${"😀".repeat(126)}](askhuman://todo/a)").isEmpty())
    }

    @Test
    fun ignoresEscapedOpenersAndRespectsExactCodeRunAndFenceLengths() {
        val ref = TodoRefs.link("one", "a")
        val text = "\\$ref ``x`$ref``\n  ~~~~txt\n~~~\n$ref\n~~~~~\n$ref\n```\n$ref"
        assertEquals(1, TodoRefs.find(text).size)
        assertEquals(1, TodoRefs.find("unclosed ` $ref").size)
    }
}
