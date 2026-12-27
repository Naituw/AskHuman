package com.naituw.humaninloop.markdown

internal fun isMarkdownSpace(c: Char): Boolean = c in '\t'..'\r' || c == '\u0085' || Character.isSpaceChar(c)

internal val whitespace = Regex("""[\p{Z}\t-\r\u0085]+""")

internal fun String.singleLine(): String = trim(::isMarkdownSpace).replace(whitespace, " ")

/** List and tray previews count Unicode scalar values, independent of the renderer. */
object PreviewLine {
    const val MAX_CHARS = 100
    const val TRAY_MAX_CHARS = 40

    fun make(raw: String, max: Int = MAX_CHARS): String = clip(flatten(raw, max), max)

    fun clip(text: String, max: Int): String {
        if (max >= text.length || text.codePointCount(0, text.length) <= max) return text
        return text.substring(0, text.offsetByCodePoints(0, max)).trimEnd(::isMarkdownSpace) + "…"
    }

    /** Stop after the first complete line that would overflow the preview. */
    fun flatten(raw: String, stopAfter: Int = Int.MAX_VALUE): String = buildString {
        var fence = ""
        var scalars = 0
        for (source in raw.lineSequence()) {
            val line = source.trim(::isMarkdownSpace)
            if (line.isEmpty()) continue
            if (line.startsWith("```") || line.startsWith("~~~")) {
                val marker = line.takeWhile { it == line.first() }
                if (fence.isEmpty()) {
                    fence = marker
                    continue
                }
                if (line == marker && marker.startsWith(fence)) {
                    fence = ""
                    continue
                }
            }
            if (fence.isEmpty() && (rule.matches(line) || divider.matches(line))) continue
            val words = (if (fence.isEmpty()) plainLine(line) else line).singleLine()
            if (words.isEmpty()) continue
            if (isNotEmpty()) {
                append(' ')
                scalars++
            }
            append(words)
            scalars += words.codePointCount(0, words.length)
            if (scalars > stopAfter) break
        }
    }

    // Use the same Unicode whitespace class on the JVM and Android.
    private fun pattern(source: String) = Regex(source.replace("""\s""", """[\p{Z}\t-\r\u0085]"""))

    private val rule = pattern("""(?:[-*_]\s*){3,}+""")
    private val divider = pattern("""\|?(?:\s*:?-{3,}:?\s*\|)++\s*(?::?-{3,}:?\s*\|?)?""")
    private val inline = pattern(
        """`+([^`]+)`+|`+|\\<|&lt;([Bb][Rr]\s*/?)&gt;|<[Bb][Rr](?:\s(?:[^"'<>]|"[^"]*"|'[^']*')*+)?/?>""",
    )
    private val codeIndex = Regex("""`([0-9]+)`""")
    private val markup = listOf(
        pattern("""^(?:>\s*)++""") to "",
        pattern("""^#{1,6}\s+""") to "",
        pattern("""^[-*+]\s+(?:\[[ xX]\]\s+)?""") to "",
        pattern("""!\[([^\]]*)\]\([^)]*\)""") to "$1",
        pattern("""\[([^\]]+)\]\([^)]*\)""") to "$1",
        pattern("""~~([^~]+)~~""") to "$1",
        pattern("""\*\*([^*]+)\*\*""") to "$1",
        pattern("""(^|[^A-Za-z0-9_])__([^_]+)__(?=[^A-Za-z0-9_]|\z)""") to "$1$2",
        pattern("""\*([^*]+)\*""") to "$1",
        pattern("""(^|[^A-Za-z0-9_])_([^_]+)_(?=[^A-Za-z0-9_]|\z)""") to "$1$2",
        pattern("""\*""") to "",
    )

    private fun plainLine(line: String): String {
        // Mask code before stripping markup so literal breaks and formatting survive.
        val code = mutableListOf<String>()
        val masked = inline.replace(line) { match ->
            when {
                match.groups[1] != null -> {
                    code.add(match.groupValues[1])
                    "`${code.lastIndex}`"
                }
                match.groups[2] != null -> "<${match.groupValues[2]}>"
                match.value.startsWith('\\') -> "<"
                match.value.startsWith('`') -> ""
                else -> " "
            }
        }
        val plain = markup.fold(masked) { text, (regex, replacement) -> regex.replace(text, replacement) }
        if (code.isEmpty()) return plain
        return codeIndex.replace(plain) { code[it.groupValues[1].toInt()] }
    }
}
