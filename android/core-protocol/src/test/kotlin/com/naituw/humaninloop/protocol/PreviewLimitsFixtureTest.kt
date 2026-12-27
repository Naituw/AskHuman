package com.naituw.humaninloop.protocol

import com.naituw.humaninloop.protocol.PreviewLimits.Kind
import com.naituw.humaninloop.protocol.PreviewLimits.Measure
import kotlinx.serialization.json.jsonObject
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.DynamicTest.dynamicTest
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestFactory

class PreviewLimitsFixtureTest {
    private val root = fixture("preview-limits/cases.json")

    @Test
    fun limits() {
        val limits = root.getValue("limits").jsonObject
        assertEquals(limits.int("sourceBytes"), PreviewLimits.SOURCE_BYTES)
        assertEquals(limits.int("sourceLines"), PreviewLimits.SOURCE_LINES)
        assertEquals(limits.int("renderBytes"), PreviewLimits.RENDER_BYTES)
        assertEquals(limits.int("renderLines"), PreviewLimits.RENDER_LINES)
        assertEquals(limits.int("diffLineBytes"), PreviewLimits.DIFF_LINE_BYTES)
        assertEquals(limits.int("htmlElements"), PreviewLimits.HTML_ELEMENTS)
    }

    @TestFactory
    fun decisions() = root.cases("decide").map { row ->
        dynamicTest(row.string("name")) {
            val kind = Kind.valueOf(row.string("kind").uppercase())
            val measure = Measure(row.int("bytes"), row.int("lines"), row.int("elements"), row.int("longestLine"))
            assertEquals(row.string("tier"), PreviewLimits.decide(kind, measure).name.lowercase())
        }
    }

    @TestFactory
    fun measurements() = root.cases("measure").map { row ->
        dynamicTest(row.string("name")) {
            val bytes = row.string("text").encodeToByteArray()
            for (kind in Kind.entries) {
                val expected = Measure(
                    bytes.size,
                    row.int("lines"),
                    elements = if (kind == Kind.HTML) row.int("elements") else 0,
                    longestLine = if (kind == Kind.DIFF) row.int("longestLine") else 0,
                )
                assertEquals(expected, PreviewLimits.measure(kind, bytes))
            }
        }
    }
}
