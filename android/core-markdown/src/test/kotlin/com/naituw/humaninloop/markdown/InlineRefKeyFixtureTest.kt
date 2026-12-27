package com.naituw.humaninloop.markdown

import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.DynamicTest.dynamicTest
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestFactory

class InlineRefKeyFixtureTest {
    @TestFactory
    fun references() = fixture("wire-v1/inline_ref_keys").jsonObject.getValue("cases").jsonArray.map {
        val case = it.jsonObject
        val raw = case.string("raw")
        dynamicTest(raw) {
            val range = case.getValue("line_range").takeUnless { it == JsonNull }?.jsonObject?.let {
                LineRange(it.string("start").toLong(), it.string("end").toLong())
            }
            val expected = NormalizedInlineHref(case.string("canonical"), case.string("ref_key"), range)
            assertEquals(expected, InlineRefKey.normalize(raw))
        }
    }

    @Test
    fun decodesEachRunOnceAndPreservesInvalidRunsAndPlusSigns() {
        assertEquals("a+%23%20%FF/b", InlineRefKey.percentDecodeLossy("a+%2523%20%FF/%62"))
        assertEquals("a?#b:1", InlineRefKey.normalize(" a%3F%23b%3A1?raw#L3 ")?.canonical)
        assertNull(InlineRefKey.normalize("#L8"))
        assertNull(InlineRefKey.normalize(" ?raw "))
    }

    @Test
    fun validFragmentsOverrideSuffixesAndRangesClampAtTheirStart() {
        assertEquals(LineRange(12, 12), InlineRefKey.normalize("a:5:4#l12-L2")?.lineRange)
        assertEquals(LineRange(5, 9), InlineRefKey.normalize("a:5-9#L0")?.lineRange)
        assertEquals(LineRange(9, 9), InlineRefKey.normalize("a:9-0")?.lineRange)
        assertEquals(LineRange(4294967295L, 4294967295L), InlineRefKey.parseFragmentLineRange("L4294967295"))
        for (fragment in listOf("L4294967296", "0", "L", "1-2-3", "-1", "+3", "١", "l2-")) {
            assertNull(InlineRefKey.parseFragmentLineRange(fragment), fragment)
        }
    }
}
