package com.naituw.humaninloop.markdown

import java.io.File
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DynamicTest.dynamicTest
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestFactory

internal fun fixture(path: String): JsonElement =
    Json.parseToJsonElement(File(System.getProperty("askhuman.fixtures.dir"), "$path.json").readText())

internal fun JsonObject.string(key: String): String = getValue(key).jsonPrimitive.content

class PreviewLineFixtureTest {
    private val data = fixture("preview-line/cases").jsonObject

    @TestFactory
    fun previews() = data.getValue("cases").jsonArray.map { element ->
        val case = element.jsonObject
        dynamicTest(case.string("name")) {
            val text = case.string("text")
            val max = case.getValue("max").jsonPrimitive.int
            val expected = case.string("expected")
            assertEquals(expected, PreviewLine.make(text, max))
            assertEquals(expected, PreviewLine.clip(PreviewLine.flatten(text), max))
        }
    }

    @Test
    fun rowAndTrayLimitsCountScalars() {
        assertEquals(data.getValue("maxChars").jsonPrimitive.int, PreviewLine.MAX_CHARS)
        val text = "😀".repeat(101)
        assertEquals("😀".repeat(100) + "…", PreviewLine.make(text))
        assertEquals("😀".repeat(40) + "…", PreviewLine.make(text, PreviewLine.TRAY_MAX_CHARS))
        assertEquals("…", PreviewLine.make("x", 0))
    }

    @Test
    fun stopsAtTheFirstOverflowingLine() {
        val report = (1..5000).joinToString("\n") { "- **step** $it" }
        val partial = PreviewLine.flatten(report, 10)
        assertEquals("step 1 step 2", partial)
        assertTrue(PreviewLine.flatten(report).length > 40_000)
        assertEquals(PreviewLine.clip(partial, 10), PreviewLine.make(report, 10))
    }
}
