package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.MarkView

object SessionMarkValidator {
    private fun blocked(cp: Int) = cp in 0xD800..0xDFFF ||
        SessionMarkVocab.blockedRanges.any { cp in it } || SessionMarkVocab.emojiRanges.any { cp in it }

    fun normalizeGlyph(raw: String): String? {
        if (raw.startsWith("i:")) return raw.takeIf { it.drop(2) in SessionMarkVocab.icons }
        if (raw.codePointCount(0, raw.length) != 1 || blocked(raw.codePointAt(0))) return null
        return raw.uppercase().takeIf { it.codePointCount(0, it.length) == 1 } ?: raw
    }

    fun normalizeLabel(raw: String): String? {
        val label = StringBuilder()
        var space = false
        var length = 0
        val points = raw.codePoints().iterator()
        while (points.hasNext()) {
            val cp = points.nextInt()
            if (SessionMarkVocab.separatorRanges.any { cp in it }) {
                space = label.isNotEmpty()
                continue
            }
            if (blocked(cp)) return null
            length += if (space) 2 else 1
            if (length > SessionMarkVocab.maxLabelChars) return null
            if (space) label.append(' ')
            space = false
            label.appendCodePoint(cp)
        }
        return label.toString()
    }

    fun normalize(mark: MarkView): MarkView? {
        if (mark.color !in SessionMarkVocab.colors) return null
        return MarkView(normalizeGlyph(mark.glyph) ?: return null, mark.color, normalizeLabel(mark.label) ?: return null)
    }
}
