package com.naituw.humaninloop.protocol

object PreviewLimits {
    const val SOURCE_BYTES = MAX_ASSET_BYTES
    const val SOURCE_LINES = 200_000
    const val RENDER_BYTES = 2 * 1024 * 1024
    const val RENDER_LINES = 20_000
    const val DIFF_LINE_BYTES = 16 * 1024
    const val HTML_ELEMENTS = 100_000

    enum class Kind { HTML, MARKDOWN, DIFF, TEXT }
    enum class Tier { RICH, SOURCE, EXTERNAL }

    data class Measure(
        val bytes: Int = 0,
        val lines: Int = 0,
        val elements: Int = 0,
        val longestLine: Int = 0,
    )

    fun decide(kind: Kind, measure: Measure): Tier = with(measure) {
        if (bytes > SOURCE_BYTES) return Tier.EXTERNAL
        val rich = when (kind) {
            Kind.TEXT -> false
            Kind.HTML -> elements <= HTML_ELEMENTS
            Kind.MARKDOWN -> bytes <= RENDER_BYTES && lines <= RENDER_LINES
            Kind.DIFF -> bytes <= RENDER_BYTES && lines <= RENDER_LINES && longestLine <= DIFF_LINE_BYTES
        }
        when {
            rich -> Tier.RICH
            lines > SOURCE_LINES -> Tier.EXTERNAL
            else -> Tier.SOURCE
        }
    }

    fun measure(kind: Kind, utf8: ByteArray) = Measure(
        bytes = utf8.size,
        lines = countLines(utf8),
        elements = if (kind == Kind.HTML) countElements(utf8) else 0,
        longestLine = if (kind == Kind.DIFF) longestLine(utf8) else 0,
    )

    fun countLines(bytes: ByteArray): Int =
        bytes.count { it == LF } + if (bytes.isNotEmpty() && bytes.last() != LF) 1 else 0

    fun countElements(bytes: ByteArray): Int {
        var count = 0
        for (i in 1 until bytes.size) {
            if (bytes[i - 1].toInt() != '<'.code) continue
            val next = bytes[i].toInt().toChar()
            if (next in 'a'..'z' || next in 'A'..'Z') count++
        }
        return count
    }

    fun longestLine(bytes: ByteArray): Int {
        var start = 0
        var longest = 0
        for (end in 0..bytes.size) {
            if (end < bytes.size && bytes[end] != LF) continue
            val cr = end > start && bytes[end - 1].toInt() == '\r'.code
            longest = maxOf(longest, end - start - if (cr) 1 else 0)
            start = end + 1
        }
        return longest
    }

    private const val LF: Byte = 10
}
