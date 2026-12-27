package com.naituw.humaninloop.markdown

import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.DynamicTest.dynamicTest
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestFactory

class InlineSpacingFixtureTest {
    @TestFactory
    fun spacing() = fixture("wire-v1/inline_spacing").jsonArray.map {
        val case = it.jsonObject
        val source = case.string("source")
        dynamicTest(source) {
            val result = InlineSpacing.analyze(source)
            assertEquals(case.string("text"), result.text)
            val expected = case.getValue("gaps").jsonArray.map { it.jsonPrimitive.content }
            assertEquals(expected, result.gaps.map { it.name.lowercase() })
        }
    }

    @Test
    fun supplementaryLettersMarksAndNumbersUseUnicodeBoundaries() {
        val result = InlineSpacing.analyze("𠀀`a`² e\u0301[x](./x)👋 `end`字")
        assertEquals("𠀀a² e\u0301x👋 end字", result.text)
        assertEquals(listOf(InlineSpacing.Gap.BOTH, InlineSpacing.Gap.START, InlineSpacing.Gap.END), result.gaps)
    }
}
