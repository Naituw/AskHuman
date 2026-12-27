package com.naituw.humaninloop.engine

import kotlinx.serialization.json.*
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test
import java.io.File

class SessionMarkValidatorFixtureTest {
    @Test
    fun sharedCases() {
        val path = File(System.getProperty("askhuman.repo.root"), "src/lib/sessionMarkCases.json")
        val cases = Json.parseToJsonElement(path.readText()).jsonObject
        fun checkCases(key: String, count: Int, normalize: (String) -> String?) {
            val rows = cases.getValue(key).jsonArray
            assertEquals(count, rows.size)
            for (row in rows) {
                val input = row.jsonObject.getValue("input").jsonPrimitive.content
                val expected = row.jsonObject.getValue("expect").jsonPrimitive.contentOrNull
                assertEquals(expected, normalize(input), row.toString())
            }
        }
        checkCases("glyph", 31, SessionMarkValidator::normalizeGlyph)
        checkCases("label", 10, SessionMarkValidator::normalizeLabel)
    }

    @Test
    fun countsScalarsIncludingSupplementaryLetters() {
        assertEquals("𐐀", SessionMarkValidator.normalizeGlyph("𐐨"))
        assertEquals("𐐀".repeat(8), SessionMarkValidator.normalizeLabel("𐐀".repeat(8)))
        assertEquals(null, SessionMarkValidator.normalizeLabel("𐐀".repeat(9)))
    }
}
