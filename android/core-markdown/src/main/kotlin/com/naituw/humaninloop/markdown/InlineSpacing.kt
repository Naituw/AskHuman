package com.naituw.humaninloop.markdown

/** Visual spacing at links and inline code never inserts characters into searchable text. */
object InlineSpacing {
    enum class Gap { NONE, START, END, BOTH }

    /** Gaps follow links and code spans in document order, including code inside a link. */
    data class Result(val text: String, val gaps: List<Gap>)

    private val startsWord = Regex("""^[\p{L}\p{N}]""")
    private val endsWord = Regex("""[\p{L}\p{M}\p{N}]\z""")

    fun analyze(source: String): Result = analyze(NativeMarkdown.parseInline(source))

    fun analyze(content: Inlines): Result {
        val text = StringBuilder()
        val gaps = mutableListOf<Gap>()
        var previousItem: Int? = null
        var afterWord = false

        fun item(nested: Boolean) {
            val before = !nested && (afterWord || previousItem != null)
            gaps.add(if (before) Gap.START else Gap.NONE)
            if (!nested) {
                previousItem = gaps.lastIndex
                afterWord = false
            }
        }

        fun visit(nodes: Inlines, nested: Boolean = false) {
            for (node in nodes) {
                when (node) {
                    is MarkdownInline.Strong -> visit(node.content, nested)
                    is MarkdownInline.Emphasis -> visit(node.content, nested)
                    is MarkdownInline.Strike -> visit(node.content, nested)
                    is MarkdownInline.Text -> {
                        text.append(node.text)
                        if (nested || node.text.isEmpty()) continue
                        val previous = previousItem
                        if (previous != null && startsWord.containsMatchIn(node.text)) {
                            gaps[previous] = if (gaps[previous] == Gap.START) Gap.BOTH else Gap.END
                        }
                        afterWord = endsWord.containsMatchIn(node.text)
                        previousItem = null
                    }
                    is MarkdownInline.Code -> {
                        item(nested)
                        text.append(node.text)
                    }
                    is MarkdownInline.Link -> {
                        item(nested)
                        val index = gaps.lastIndex
                        visit(node.label, nested = true)
                        if (previousItem == null) gaps[index] = Gap.NONE
                    }
                    is MarkdownInline.Image -> {
                        previousItem = null
                        afterWord = false
                    }
                }
            }
        }

        visit(content)
        return Result(text.toString(), gaps)
    }
}
