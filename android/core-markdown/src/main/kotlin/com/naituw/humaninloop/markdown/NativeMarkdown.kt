package com.naituw.humaninloop.markdown

import java.text.Normalizer

typealias Inlines = List<MarkdownInline>

sealed interface MarkdownInline {
    data class Text(val text: String) : MarkdownInline
    data class Code(val text: String) : MarkdownInline
    data class Strong(val content: Inlines) : MarkdownInline
    data class Emphasis(val content: Inlines) : MarkdownInline
    data class Strike(val content: Inlines) : MarkdownInline
    data class Link(val href: String, val label: Inlines) : MarkdownInline
    data class Image(val source: String, val alt: String) : MarkdownInline

    val plainText: String
        get() = when (this) {
            is Text -> text
            is Code -> text
            is Strong -> content.plainText
            is Emphasis -> content.plainText
            is Strike -> content.plainText
            is Link -> label.plainText
            is Image -> alt
        }
}

val Inlines.plainText: String get() = joinToString("") { it.plainText }

enum class FenceDirective { MERMAID, HTML_MANUAL, HTML_AUTO }
enum class Alignment { LEADING, CENTER, TRAILING }

data class MarkdownListItem(val blocks: List<MarkdownBlock>, val checked: Boolean? = null)

sealed interface MarkdownBlock {
    data class Heading(val level: Int, val content: Inlines) : MarkdownBlock
    data class Paragraph(val content: Inlines) : MarkdownBlock
    data class ListBlock(val ordered: Boolean, val start: Int, val items: List<MarkdownListItem>) : MarkdownBlock
    data class Quote(val blocks: List<MarkdownBlock>) : MarkdownBlock
    data class Code(val language: String?, val text: String, val directive: FenceDirective? = null) : MarkdownBlock
    data class Table(
        val header: List<Inlines>,
        val rows: List<List<Inlines>>,
        val alignments: List<Alignment>,
    ) : MarkdownBlock
    data class Image(val source: String, val alt: String) : MarkdownBlock
    data object Rule : MarkdownBlock

    val plainText: String
        get() = when (this) {
            is Heading -> content.plainText
            is Paragraph -> content.plainText
            is ListBlock -> items.joinToString(" ") { item -> item.blocks.joinToString(" ") { it.plainText } }
            is Quote -> blocks.joinToString(" ") { it.plainText }
            is Code -> text
            is Table -> (header + rows.flatten()).joinToString(" ") { it.plainText }
            is Image -> alt
            Rule -> ""
        }
}

data class FindLeaf(val path: List<Int>, val text: String, val collapsesWhitespace: Boolean = true)

/** Render data only. Link destinations and image sources are inert until authorized by the host. */
object NativeMarkdown {
    fun parse(source: String): List<MarkdownBlock> = BlockParser(source.lines()).parse()

    fun parseInline(source: String): Inlines = InlineParser(source).parse()

    fun plainText(source: String): String = parse(source).joinToString(" ") { it.plainText }.singleLine()

    /** List items, quotes and table cells keep their own positions in reading order. */
    fun findLeaves(blocks: List<MarkdownBlock>): List<FindLeaf> = buildList {
        fun leaf(path: List<Int>, text: String, collapse: Boolean = true) {
            if (text.isNotEmpty()) add(FindLeaf(path, text, collapse))
        }
        fun visit(children: List<MarkdownBlock>, prefix: List<Int>) {
            children.forEachIndexed { index, block ->
                val path = prefix + index
                when (block) {
                    is MarkdownBlock.ListBlock -> block.items.forEachIndexed { item, entry ->
                        visit(entry.blocks, path + item)
                    }
                    is MarkdownBlock.Quote -> visit(block.blocks, path)
                    is MarkdownBlock.Table -> (listOf(block.header) + block.rows).forEachIndexed { row, cells ->
                        cells.forEachIndexed { col, cell -> leaf(path + row + col, cell.plainText) }
                    }
                    else -> leaf(path, block.plainText, block !is MarkdownBlock.Code)
                }
            }
        }
        visit(blocks, emptyList())
    }
}

private val heading = Regex("""^ {0,3}(#{1,6})(?:[ \t]+|$)""")
private val setext = Regex(""" {0,3}(=+|-+)[ \t]*""")
private val closingHashes = Regex("""[ \t]+#+$""")
private val rule = Regex(""" {0,3}(?:(?:-[ \t]*){3,}+|(?:\*[ \t]*){3,}+|(?:_[ \t]*){3,}+)""")
private val fence = Regex("""^( {0,3})(`{3,}|~{3,})(.*)""")
private val quote = Regex("""^ {0,3}>[ \t]?""")
private val listMarker = Regex("""^( {0,3})([-+*]|([0-9]{1,9})[.)])(?:[ \t]+|$)""")
private val checkbox = Regex("""^\[([ xX])][ \t]+""")
private val separator = Regex(""":?-+:?""")
private const val MAX_NESTING = 32

private class BlockParser(private val lines: List<String>, private val depth: Int = 0) {
    private var at = 0

    fun parse(): List<MarkdownBlock> = buildList {
        while (at < lines.size) {
            val line = lines[at]
            val opening = fence.find(line)
            val title = heading.find(line)
            val marker = listMarker.find(line)
            val alignments = tableHeader(at)
            when {
                line.isBlank() -> at++
                opening != null -> add(code(opening))
                title != null -> {
                    val text = line.drop(title.value.length).trimEnd().replace(closingHashes, "")
                    addAll(inlineBlocks(text, title.groupValues[1].length))
                    at++
                }
                rule.matches(line) -> {
                    add(MarkdownBlock.Rule)
                    at++
                }
                depth < MAX_NESTING && quote.containsMatchIn(line) -> {
                    val inner = mutableListOf<String>()
                    while (at < lines.size && quote.containsMatchIn(lines[at])) {
                        inner.add(lines[at++].replaceFirst(quote, ""))
                    }
                    add(MarkdownBlock.Quote(BlockParser(inner, depth + 1).parse()))
                }
                depth < MAX_NESTING && marker != null -> add(list(marker))
                alignments != null -> add(table(alignments))
                else -> {
                    val start = at++
                    while (at < lines.size && !startsBlock(at) && !setext.matches(lines[at])) at++
                    val text = lines.subList(start, at).joinToString("\n") { it.trim() }
                    val underline = lines.getOrNull(at)?.let(setext::matchEntire)
                    val level = underline?.let { if (it.groupValues[1].first() == '=') 1 else 2 }
                    addAll(inlineBlocks(text, level))
                    if (underline != null) at++
                }
            }
        }
    }

    private fun startsBlock(index: Int): Boolean = startsNonTableBlock(lines[index]) || tableHeader(index) != null

    private fun startsNonTableBlock(line: String): Boolean {
        return line.isBlank() || heading.containsMatchIn(line) || rule.matches(line) || fence.containsMatchIn(line) ||
            quote.containsMatchIn(line) || listMarker.containsMatchIn(line)
    }

    private fun inlineBlocks(text: String, level: Int? = null): List<MarkdownBlock> = buildList {
        val nodes = NativeMarkdown.parseInline(text)
        var start = 0
        fun flush(end: Int) {
            if (end <= start) return
            val content = nodes.subList(start, end)
            add(if (level == null) MarkdownBlock.Paragraph(content) else MarkdownBlock.Heading(level, content))
        }
        nodes.forEachIndexed { index, node ->
            if (node is MarkdownInline.Image) {
                flush(index)
                add(MarkdownBlock.Image(node.source, node.alt))
                start = index + 1
            }
        }
        flush(nodes.size)
    }

    private fun code(opening: MatchResult): MarkdownBlock.Code {
        val (indent, marker, info) = opening.destructured
        val tokens = info.trim().lowercase().split(whitespace)
        val language = tokens.first().ifEmpty { null }
        val directive = when (language) {
            "mermaid" -> FenceDirective.MERMAID
            "htm", "html" -> if ("preview" in tokens) FenceDirective.HTML_AUTO else FenceDirective.HTML_MANUAL
            else -> null
        }
        val start = ++at
        while (at < lines.size) {
            val candidate = lines[at].trim()
            if (candidate.startsWith(marker) && candidate.all { it == marker[0] }) break
            at++
        }
        val end = if (at == lines.size && lines.last().isEmpty()) at - 1 else at
        val text = lines.subList(start, end).joinToString("\n") { line ->
            line.drop(line.take(indent.length).takeWhile { it == ' ' }.length)
        }
        if (at < lines.size) at++
        return MarkdownBlock.Code(language, text, directive)
    }

    private fun list(first: MatchResult): MarkdownBlock.ListBlock {
        val ordinal = first.groupValues[3].toIntOrNull()
        val items = mutableListOf<MarkdownListItem>()
        while (at < lines.size) {
            val marker = listMarker.find(lines[at]) ?: break
            if (marker.groupValues[1] != first.groupValues[1] ||
                marker.groupValues[2].last() != first.groupValues[2].last() || rule.matches(lines[at])) break
            val indent = marker.value.length
            val content = lines[at++].drop(indent)
            val task = checkbox.find(content)
            val inner = mutableListOf(content.drop(task?.value?.length ?: 0))
            while (at < lines.size) {
                val next = lines[at]
                when {
                    next.isBlank() -> inner.add("")
                    next.take(indent).all { it == ' ' } -> inner.add(next.drop(indent))
                    inner.last().isNotBlank() && !startsBlock(at) -> inner.add(next)
                    else -> break
                }
                at++
            }
            val checked = task?.let { it.groupValues[1] != " " }
            items.add(MarkdownListItem(BlockParser(inner, depth + 1).parse(), checked))
        }
        return MarkdownBlock.ListBlock(ordinal != null, ordinal ?: 1, items)
    }

    private fun tableHeader(index: Int): List<Alignment>? {
        if ('|' !in lines[index] || index + 1 >= lines.size || '-' !in lines[index + 1]) return null
        val parts = cells(lines[index + 1])
        if (parts.any { !separator.matches(it) } || parts.size != cells(lines[index]).size) return null
        return parts.map {
            when {
                !it.endsWith(':') -> Alignment.LEADING
                it.startsWith(':') -> Alignment.CENTER
                else -> Alignment.TRAILING
            }
        }
    }

    private fun table(alignments: List<Alignment>): MarkdownBlock.Table {
        val header = cells(lines[at]).map(NativeMarkdown::parseInline)
        at += 2
        val rows = mutableListOf<List<Inlines>>()
        while (at < lines.size && '|' in lines[at] && !startsNonTableBlock(lines[at])) {
            val parts = cells(lines[at++])
            rows.add(List(header.size) { NativeMarkdown.parseInline(parts.getOrNull(it).orEmpty()) })
        }
        return MarkdownBlock.Table(header, rows, alignments)
    }

    private fun cells(line: String): List<String> {
        val raw = line.trim().removePrefix("|")
        val parts = mutableListOf<String>()
        var start = 0
        var i = 0
        while (i < raw.length) {
            when (raw[i]) {
                '\\' -> i += 2
                '`' -> {
                    val end = raw.runEnd(i)
                    i = raw.codeSpanEnd(i, end - i) ?: end
                }
                '|' -> {
                    parts.add(raw.substring(start, i))
                    start = ++i
                }
                else -> i++
            }
        }
        if (start < raw.length) parts.add(raw.substring(start))
        return parts.map { it.trim().replace("\\|", "|") }
    }
}

// Preserve unknown tags such as <filename>. Known layout tags contribute only readable text.
private val tag = Regex("""<!--[\s\S]*?-->|<(/?)([a-zA-Z][a-zA-Z0-9-]*)(?=[\s/>])(?:[^"'<>]|"[^"]*"|'[^']*')*+>""")
private val readableTags = (
    "br b strong i em s strike del ins kbd code samp var tt sub sup q span ruby rp rt details summary a img picture " +
        "p div section h1 h2 h3 h4 h5 h6 hr blockquote pre ol ul li dl dt dd table thead tbody tfoot tr th td"
    ).split(' ').toSet()
private val lineTags = setOf("tr", "li", "p", "div", "summary", "blockquote", "pre", "h1", "h2", "h3", "h4", "h5", "h6")
private val entity = Regex("""&(lt|gt|amp|quot|apos|nbsp);""")
private val entities = mapOf("lt" to "<", "gt" to ">", "amp" to "&", "quot" to "\"", "apos" to "'", "nbsp" to "\u00a0")
private val autoLink = Regex("""<((?:https?://|askhuman://)[^<>\s]+)>""", RegexOption.IGNORE_CASE)
private val linkTitle = Regex("""\s+(?:"[^"]*"|'[^']*')\z""")
private val backslashDrive = Regex("""^[A-Za-z]:\\""")

private class InlineParser(private val source: String) {
    private data class Opening(val marker: String, val index: Int)

    private val nodes = mutableListOf<MarkdownInline>()
    private val openings = mutableListOf<Opening>()
    private val text = StringBuilder()
    private var at = 0

    fun parse(): Inlines {
        while (at < source.length) {
            when (val ch = source[at]) {
                '\\' -> {
                    val next = source.getOrNull(at + 1)
                    if (next == '\n' || markdownEscape.matchesAt(source, at)) at++
                    text.append(source[at++])
                }
                '`' -> code()
                '*', '_', '~' -> emphasis(ch)
                '[' -> open("[")
                '!' -> if (source.startsWith("![", at)) open("![") else text.append(source[at++])
                ']' -> closeBracket()
                '<' -> html()
                '&' -> {
                    val match = entity.matchAt(source, at)
                    if (match == null) text.append(source[at++]) else {
                        text.append(entities.getValue(match.groupValues[1]))
                        at += match.value.length
                    }
                }
                else -> text.append(source[at++])
            }
        }
        flush()
        return nodes
    }

    private fun flush() {
        if (text.isNotEmpty()) {
            nodes.add(MarkdownInline.Text(text.toString()))
            text.clear()
        }
    }

    // Leave the literal opener in place until a closing delimiter actually matches.
    private fun open(marker: String) {
        if (openings.size < MAX_NESTING) {
            flush()
            openings.add(Opening(marker, nodes.size))
            nodes.add(MarkdownInline.Text(marker))
        } else {
            text.append(marker)
        }
        at += marker.length
    }

    private fun close(): Inlines {
        flush()
        val start = openings.removeLast().index
        val children = nodes.subList(start + 1, nodes.size).toList()
        nodes.subList(start, nodes.size).clear()
        return children
    }

    private fun code() {
        val end = source.runEnd(at)
        val width = end - at
        val after = source.codeSpanEnd(at, width)
        if (after == null) {
            text.append(source, at, end)
            at = end
            return
        }
        flush()
        val literal = source.substring(end, after - width).replace('\n', ' ')
        val pad = literal.startsWith(' ') && literal.endsWith(' ') && literal.any { it != ' ' }
        nodes.add(MarkdownInline.Code(if (pad) literal.drop(1).dropLast(1) else literal))
        at = after
    }

    private fun emphasis(ch: Char) {
        val end = source.runEnd(at)
        val left = source.getOrNull(at - 1)
        val right = source.getOrNull(end)
        val insideWord = ch == '_' && left?.isLetterOrDigit() == true && right?.isLetterOrDigit() == true
        while (at < end) {
            val marker = openings.lastOrNull()?.marker
            val width = minOf(2, end - at)
            when {
                insideWord || (ch == '~' && width == 1) -> {
                    text.append(source, at, end)
                    at = end
                }
                marker != null && marker.first() == ch && marker.length <= width && left?.isWhitespace() == false -> {
                    val children = close()
                    nodes.add(
                        when {
                            ch == '~' -> MarkdownInline.Strike(children)
                            marker.length == 2 -> MarkdownInline.Strong(children)
                            else -> MarkdownInline.Emphasis(children)
                        },
                    )
                    at += marker.length
                }
                right?.isWhitespace() == false -> open(source.substring(at, at + width))
                else -> {
                    text.append(source, at, end)
                    at = end
                }
            }
        }
    }

    private fun closeBracket() {
        val opening = openings.indexOfLast { it.marker.endsWith('[') }
        if (opening < 0) {
            text.append(source[at++])
            return
        }
        // Unclosed emphasis in the label stays literal.
        openings.subList(opening + 1, openings.size).clear()
        val end = destinationEnd()
        if (end == null) {
            openings.removeLast()
            text.append(source[at++])
            return
        }
        val destination = source.substring(at + 2, end).trim().replace(linkTitle, "").removeSurrounding("<", ">")
        val windows = backslashDrive.containsMatchIn(destination)
        val href = markdownEscape.replace(destination) {
            // Keep the separator before a dotfile in the authored reference key.
            if (windows && it.value == "\\.") it.value else it.groupValues[1]
        }
        val image = openings.last().marker == "!["
        val label = close()
        nodes.add(if (image) MarkdownInline.Image(href, label.plainText) else linkNode(href, label))
        at = end + 1
    }

    private fun linkNode(href: String, label: Inlines, autolink: Boolean = false): MarkdownInline.Link {
        val agentTarget = AgentRefs.parseHref(href)
        if (agentTarget != null) {
            val resolvedLabel = if (autolink || label.plainText.isBlank()) {
                listOf(MarkdownInline.Text(AgentRefs.kindLabel(agentTarget.kind)))
            } else {
                label
            }
            return MarkdownInline.Link(href, resolvedLabel)
        }
        return MarkdownInline.Link(href, label)
    }

    private fun destinationEnd(): Int? {
        if (!source.startsWith("](", at)) return null
        var depth = 1
        var i = at + 2
        while (i < source.length) {
            when (source[i]) {
                '\\' -> i++
                '\n' -> return null
                '(' -> depth++
                ')' -> if (--depth == 0) return i
            }
            i++
        }
        return null
    }

    private fun html() {
        val url = autoLink.matchAt(source, at)
        if (url != null) {
            flush()
            val href = url.groupValues[1]
            nodes.add(linkNode(href, listOf(MarkdownInline.Text(href)), autolink = true))
            at += url.value.length
            return
        }
        val match = tag.matchAt(source, at)
        if (match == null) {
            text.append(source[at++])
            return
        }
        at += match.value.length
        val name = match.groupValues[2].lowercase()
        val closing = match.groupValues[1].isNotEmpty()
        when {
            name.isEmpty() -> Unit
            name !in readableTags -> text.append(match.value)
            name == "br" || name == "hr" || (closing && name in lineTags) -> text.append('\n')
            closing && (name == "td" || name == "th") -> text.append('\t')
        }
    }
}

object WideBlockHeuristics {
    private val textLanguages = setOf(
        "", "text", "txt", "plain", "plaintext", "markdown", "md", "log", "output", "prompt", "quote", "note", "doc",
    )
    private val border = Regex("""\+[-=+]+\+""")
    private val gap = Regex("""[^\p{Z}\t-\r\u0085] {3,}(?=[^\p{Z}\t-\r\u0085])""")
    private val newline = Regex("""[\r\n\u000B\u000C\u0085\u2028\u2029]""")

    // BMP East Asian W/F ranges shared with WebMarkdown. Supplementary characters already occupy two offsets.
    private val wideCharacter = Regex(
        "[\u1100-\u115F\u231A-\u231B\u2329-\u232A\u23E9-\u23EC\u23F0\u23F3\u25FD-\u25FE\u2614-\u2615" +
            "\u2630-\u2637\u2648-\u2653\u267F\u268A-\u268F\u2693\u26A1\u26AA-\u26AB\u26BD-\u26BE\u26C4-\u26C5" +
            "\u26CE\u26D4\u26EA\u26F2-\u26F3\u26F5\u26FA\u26FD\u2705\u270A-\u270B\u2728\u274C\u274E" +
            "\u2753-\u2755\u2757\u2795-\u2797\u27B0\u27BF\u2B1B-\u2B1C\u2B50\u2B55\u2E80-\u2E99\u2E9B-\u2EF3" +
            "\u2F00-\u2FD5\u2FF0-\u303E\u3041-\u3096\u3099-\u30FF\u3105-\u312F\u3131-\u318E\u3190-\u31E5" +
            "\u31EF-\u321E\u3220-\u3247\u3250-\uA48C\uA490-\uA4C6\uA960-\uA97C\uAC00-\uD7A3\uF880-\uF881" +
            "\uF8A1-\uF8D6\uF900-\uFAFF\uFE10-\uFE19\uFE30-\uFE52\uFE54-\uFE66\uFE68-\uFE6B\uFF01-\uFF60" +
            "\uFFE0-\uFFE6]",
    )

    fun shouldDefaultWrap(language: String?, text: String): Boolean {
        val token = language.orEmpty().trim().takeWhile { !it.isWhitespace() }.lowercase()
        if (token !in textLanguages || text.any { it in '\u2500'..'\u257f' }) return false

        var borders = 0
        var pipeRows = 0
        val aligned = mutableMapOf<Int, Int>()
        for (line in newline.splitToSequence(text)) {
            val trimmed = line.trim()
            if (border.matches(trimmed) && ++borders == 2) return false
            if (trimmed.length >= 2 && trimmed.first() == '|' && trimmed.last() == '|' && ++pipeRows == 2) return false
            if ("   " !in line) continue
            val columns = line.replace(wideCharacter, "$0$0")
            val seen = mutableSetOf<Int>()
            for (match in gap.findAll(columns)) {
                val column = match.range.last + 1
                for (center in column - 2..column + 2) {
                    if (!seen.add(center)) continue
                    val count = aligned.getOrDefault(center, 0) + 1
                    if (count == 3) return false
                    aligned[center] = count
                }
            }
        }
        return true
    }

    fun markdownTable(table: MarkdownBlock.Table): String {
        if (table.header.isEmpty()) return ""
        fun row(cells: List<String>) = cells.joinToString(" | ", "| ", " |")
        fun render(cells: List<Inlines>) = row(table.header.indices.map {
            markdown(cells.getOrNull(it).orEmpty()).replace("|", "\\|").replace("\n", "<br>")
        })
        val divider = row(table.header.indices.map {
            when (table.alignments.getOrNull(it)) {
                Alignment.CENTER -> ":---:"
                Alignment.TRAILING -> "---:"
                else -> "---"
            }
        })
        return (listOf(render(table.header), divider) + table.rows.map(::render)).joinToString("\n")
    }

    private val entityPrefix = Regex("""&(?=[#A-Za-z][A-Za-z0-9]*;)""")
    private val special = Regex("""[\\*_`\[\]<~]""")
    private val ticks = Regex("`+")

    private fun markdown(nodes: Inlines): String = nodes.joinToString("") {
        when (it) {
            is MarkdownInline.Text -> it.text.replace(entityPrefix, "&amp;").replace(special) { m -> "\\${m.value}" }
            is MarkdownInline.Code -> {
                val value = it.text
                val marker = "`".repeat(1 + (ticks.findAll(value).maxOfOrNull { run -> run.value.length } ?: 0))
                val padded = value.startsWith(' ') && value.endsWith(' ') && value.any { c -> c != ' ' }
                val pad = if (value.startsWith('`') || value.endsWith('`') || padded) " " else ""
                "$marker$pad$value$pad$marker"
            }
            is MarkdownInline.Strong -> "**${markdown(it.content)}**"
            is MarkdownInline.Emphasis -> "*${markdown(it.content)}*"
            is MarkdownInline.Strike -> "~~${markdown(it.content)}~~"
            is MarkdownInline.Link -> "[${markdown(it.label)}](<${it.href}>)"
            is MarkdownInline.Image -> "![${it.alt}](<${it.source}>)"
        }
    }
}

object FindMatcher {
    const val LIMIT = 50_000

    private val accented = Regex("""\P{M}\p{M}++""")
    private val prose = Regex("""${whitespace.pattern}|${accented.pattern}""")

    /** Non-overlapping original UTF-16 ranges, ready for Compose highlighting. */
    fun ranges(
        query: String,
        text: String,
        caseSensitive: Boolean = false,
        collapsesWhitespace: Boolean = true,
    ): List<IntRange> {
        if (query.isEmpty() || text.isEmpty()) return emptyList()
        val needle = Normalizer.normalize(query.replace(whitespace, " "), Normalizer.Form.NFC)
        val changes = if (collapsesWhitespace) prose else accented
        val offsets = IntArray(text.length + 1)
        val haystack = buildString(text.length) {
            var copied = 0
            fun copyUntil(end: Int) {
                while (copied < end) {
                    offsets[length] = copied
                    append(text[copied++])
                }
            }
            for (match in changes.findAll(text)) {
                copyUntil(match.range.first)
                if (collapsesWhitespace && isMarkdownSpace(text[copied])) {
                    offsets[length] = copied
                    append(' ')
                } else {
                    val normalized = Normalizer.normalize(match.value, Normalizer.Form.NFC)
                    if (normalized.length > match.value.length) continue
                    for ((index, c) in normalized.withIndex()) {
                        // A composed letter can still carry marks. Only match the whole cluster.
                        offsets[length] = if (index == 0) copied else -1
                        append(c)
                    }
                }
                copied = match.range.last + 1
            }
            copyUntil(text.length)
            offsets[length] = text.length
        }
        return buildList {
            var from = 0
            while (size < LIMIT) {
                val index = haystack.indexOf(needle, from, ignoreCase = !caseSensitive)
                if (index < 0) break
                from = index + needle.length
                if (offsets[index] >= 0 && offsets[from] >= 0) add(offsets[index] until offsets[from])
            }
        }
    }
}
