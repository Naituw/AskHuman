package com.naituw.humaninloop.markdown

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

class LinkPolicyAndNativeMarkdownTest {
    private fun registered(href: String): LinkAction {
        val key = InlineRefKey.normalize(href)?.refKey ?: error("Missing reference")
        return LinkPolicy.classify(href, setOf(key))
    }

    @Test
    fun onlyValidTodoTargetsProduceInternalActions() {
        assertEquals(LinkAction.TodoRef("X_1"), LinkPolicy.classify("  ASKHUMAN://TODO/X_1 "))
        for (href in listOf("askhuman://todo/", "askhuman://todo/x?a", "askhuman://todo/x%2Fy", "askhuman://other/x")) {
            assertTrue(registered(href) is LinkAction.Rejected)
        }
    }

    @Test
    fun onlyValidAgentTargetsProduceInternalActions() {
        assertEquals(
            LinkAction.AgentRef("codex:0195a1b2-3c4d-7e8f", "codex", "0195a1b2-3c4d-7e8f"),
            LinkPolicy.classify("askhuman://agent/codex:0195a1b2-3c4d-7e8f"),
        )
        assertEquals(
            LinkAction.AgentRef("antigravity:AbCd_1234", "antigravity", "AbCd_1234"),
            LinkPolicy.classify("  ASKHUMAN://AGENT/AntiGravity:AbCd_1234  "),
        )
        for (href in listOf(
            "askhuman://agent/",
            "askhuman://agent/unknown:abcd1234",
            "askhuman://agent/codex:abc",
            "askhuman://agent/codex:a..b",
            "askhuman://agent/codex:abcd/efgh",
            "askhuman://agent/codex:abcd?x=1",
            "askhuman://agent/codex:abcd#frag",
            "askhuman://agent/codex:abcd:efgh",
        )) {
            assertTrue(LinkPolicy.classify(href) is LinkAction.Rejected, href)
            assertTrue(registered(href) is LinkAction.Rejected, href)
        }
    }

    @Test
    fun nativeMarkdownRendersAgentRefsCleanlyAndRoutesTapToAgentRefAction() {
        val inline = NativeMarkdown.parseInline("Check [Fix login](askhuman://agent/codex:0195a1b2-3c4d-7e8f) now")
        assertEquals("Check Fix login now", inline.plainText)
        val link = inline[1] as MarkdownInline.Link
        assertEquals("Fix login", link.label.plainText)
        assertEquals(
            LinkAction.AgentRef("codex:0195a1b2-3c4d-7e8f", "codex", "0195a1b2-3c4d-7e8f"),
            LinkPolicy.classify(link.href),
        )

        val emptyLabel = NativeMarkdown.parseInline("[](askhuman://agent/claude:abcd1234)").single() as MarkdownInline.Link
        assertEquals("Claude Code", emptyLabel.label.plainText)
        assertFalse("askhuman://" in emptyLabel.plainText)
        assertEquals(LinkAction.AgentRef("claude:abcd1234", "claude", "abcd1234"), LinkPolicy.classify(emptyLabel.href))

        val autolink = NativeMarkdown.parseInline("<askhuman://agent/dsh:12345678>").single() as MarkdownInline.Link
        assertEquals("DeepSeek Harness", autolink.label.plainText)
        assertFalse("askhuman://" in autolink.plainText)
        assertEquals(LinkAction.AgentRef("dsh:12345678", "dsh", "12345678"), LinkPolicy.classify(autolink.href))
    }

    @Test
    fun rejectsUnsupportedSchemesEvenWithMatchingKeys() {
        for (href in listOf(
            "JaVaScRiPt:alert(1)", "javascript:42", "vbscript:run", "data:text/html,hi", "content://provider/doc",
            "file:/tmp/a", "file:relative", "intent://app", "mailto:me@example.invalid", "tel:42", "java%73cript%3Aalert",
            "x://example.invalid/doc",
        )) {
            assertTrue(registered(href) is LinkAction.Rejected)
        }
        for (href in listOf("", "  ", "#section", "http:missing", "https://", "https://a:0", "https://a:99999")) {
            assertTrue(LinkPolicy.classify(href) is LinkAction.Rejected)
        }
    }

    @Test
    fun recognizesOnlyExactHttpLoopbackHosts() {
        val url = "HTTP://LOCALHOST:8080/a?x=1#hash"
        assertEquals(LinkAction.Localhost(url, "localhost", 8080), LinkPolicy.classify(url))
        val ipv4 = "http://127.0.0.1"
        assertEquals(LinkAction.Localhost(ipv4, "127.0.0.1", 80), LinkPolicy.classify(ipv4))
        val ipv6 = "https://[::1]/"
        assertEquals(LinkAction.Localhost(ipv6, "::1", 443), LinkPolicy.classify(ipv6))
        for (external in listOf("https://localhost.example.org", "http://example.org/?q=localhost", "https://example.org")) {
            assertEquals(LinkAction.ExternalWeb(external), LinkPolicy.classify(external))
        }
        for (invalid in listOf("http://user@localhost", "http://localhost@example.org", "https://local\nhost", "http://localhost:")) {
            assertTrue(LinkPolicy.classify(invalid) is LinkAction.Rejected)
        }
    }

    @Test
    fun fileLookupUsesOnlyTheMessagesRegisteredKeyAndKeepsTheLineRange() {
        val href = "file:///tmp/My%20Doc.md#L4-L6"
        val key = InlineRefKey.computeRefKey("file:///tmp/My Doc.md")
        assertTrue(LinkPolicy.classify(href) is LinkAction.Rejected)
        assertTrue(LinkPolicy.classify("file:///tmp/other.md", setOf(key)) is LinkAction.Rejected)
        assertEquals(LinkAction.LocalFile("/tmp/My Doc.md", 4, 6, key), LinkPolicy.classify(href, setOf(key)))
        assertEquals("/tmp/code.kt", (registered("file://localhost/tmp/code.kt") as LinkAction.LocalFile).path)
        assertEquals("C:/src/code.kt", (registered("file:///C:/src/code.kt") as LinkAction.LocalFile).path)
    }

    @Test
    fun relativeAndAbsoluteFilesAlsoNeedMessageAuthorization() {
        for (file in listOf("src/main.kt", "README.md", "./README.md", "/tmp/main.kt", "C:\\src\\main.kt")) {
            assertTrue(LinkPolicy.classify(file) is LinkAction.Rejected)
            val key = InlineRefKey.computeRefKey(file)
            assertEquals(LinkAction.LocalFile(file, 12, 12, key), LinkPolicy.classify("$file:12:3", setOf(key)))
        }
    }

    @Test
    fun refusesRemoteAuthoritiesTraversalAndControlsAfterDecoding() {
        for (file in listOf(
            "file://remote.invalid/tmp/x", "file:////remote.invalid/tmp/x", "//remote.invalid/x", "\\\\remote.invalid\\x",
            "%2F%2Fremote.invalid/x", "../outside", "dir/../../outside", "%2e%2e%5coutside", "/tmp/a%00b",
        )) {
            assertTrue(registered(file) is LinkAction.Rejected)
        }
    }

    @Test
    fun rendersHeadingsSoftAndHardBreaksAndRulesInReadingOrder() {
        val blocks = NativeMarkdown.parse("## Title ##\r\n\r\nfirst\nsecond\\\nthird  \nlast\n\n---\n\n# Next")
        assertEquals(2, (blocks.first() as MarkdownBlock.Heading).level)
        assertEquals(listOf("Title", "first\nsecond\nthird\nlast", "", "Next"), blocks.map { it.plainText })
        assertEquals(MarkdownBlock.Rule, blocks[2])
        assertTrue(NativeMarkdown.parse("").isEmpty())
    }

    @Test
    fun distinguishesUnderlinedHeadingsFromRulesAndStopsTablesAtHeadings() {
        val source = "Title\n===\n\nNext\n---\n\n---\n\nA | B\n---|---\n# One | Two"
        val blocks = NativeMarkdown.parse(source)
        assertEquals(1, (blocks[0] as MarkdownBlock.Heading).level)
        assertEquals(2, (blocks[1] as MarkdownBlock.Heading).level)
        assertEquals(MarkdownBlock.Rule, blocks[2])
        assertTrue((blocks[3] as MarkdownBlock.Table).rows.isEmpty())
        assertEquals("One | Two", (blocks[4] as MarkdownBlock.Heading).plainText)
    }

    @Test
    fun keepsFormattingNestedAndDestinationsSeparateFromTheVisibleText() {
        val inline = NativeMarkdown.parseInline("**bold *soft*** ~~gone~~ [`code`](https://example.org/a(b) \"title\")")
        assertEquals("bold soft gone code", inline.plainText)
        val strong = inline.first() as MarkdownInline.Strong
        assertTrue(strong.content.last() is MarkdownInline.Emphasis)
        assertTrue(inline[2] is MarkdownInline.Strike)
        val link = inline.last() as MarkdownInline.Link
        assertEquals("https://example.org/a(b)", link.href)
        assertEquals(MarkdownInline.Code("code"), link.label.single())
        assertEquals(LinkAction.ExternalWeb(link.href), LinkPolicy.classify(link.href))
    }

    @Test
    fun preservesDotfileSeparatorsOnlyInBackslashDriveDestinations() {
        fun href(markdown: String) = (NativeMarkdown.parseInline(markdown).single() as MarkdownInline.Link).href
        assertEquals("""C:\work\.env""", href("""[settings](C:\work\.env)"""))
        assertEquals("""C:\work\.env""", href("""[settings](C:\\work\\.env)"""))
        val image = NativeMarkdown.parseInline("""![icon](<d:\My Project\.github\a\(1\).png> "Icon")""")
        assertEquals("""d:\My Project\.github\a(1).png""", (image.single() as MarkdownInline.Image).source)
        assertEquals("notes.md", href("""[relative](notes\.md)"""))
        assertEquals("https://example.invalid/v.1", href("""[web](https://example.invalid/v\.1)"""))
    }

    @Test
    fun preservesUnmatchedDelimitersAndEscapedLiterals() {
        val source = """some_name_with_parts \*literal\* [not a link] and **unfinished"""
        assertEquals("some_name_with_parts *literal* [not a link] and **unfinished", NativeMarkdown.plainText(source))
        assertEquals("x `y` z", NativeMarkdown.plainText("``x `y` z``"))
    }

    @Test
    fun nativeHtmlFallbackKeepsLayoutAndLiteralPlaceholdersInert() {
        val source = "List<T> &lt;br&gt; \\<br> <kbd>K</kbd> a<br title='>'>b `<br>`"
        assertEquals("List<T> <br> <br> K a\nb <br>", NativeMarkdown.parse(source).single().plainText)
        assertEquals("Title Result", NativeMarkdown.plainText("<details>\n<summary>Title</summary>\n\n**Result**\n\n</details>"))
        assertEquals("a\tb\n", NativeMarkdown.parse("<tr><td>a</td>b</tr>").single().plainText)
    }

    @Test
    fun listsRetainStartNumberNestingAndReadOnlyTaskState() {
        val source = "- [x] one\n- [ ] two\n  continued\n  - nested\n- three\n\n3. third\n4. fourth"
        val blocks = NativeMarkdown.parse(source)
        val list = blocks[0] as MarkdownBlock.ListBlock
        assertFalse(list.ordered)
        assertEquals(listOf(true, false, null), list.items.map { it.checked })
        assertEquals("two\ncontinued", list.items[1].blocks.first().plainText)
        assertTrue(list.items[1].blocks[1] is MarkdownBlock.ListBlock)
        val ordered = blocks[1] as MarkdownBlock.ListBlock
        assertTrue(ordered.ordered)
        assertEquals(3, ordered.start)
        assertEquals("third fourth", ordered.plainText)
    }

    @Test
    fun quoteAndListLeavesFollowTheBlockPath() {
        val blocks = NativeMarkdown.parse("> first\n> line\n>\n> - two\n>   - three\n\nend")
        assertTrue(blocks.first() is MarkdownBlock.Quote)
        val leaves = NativeMarkdown.findLeaves(blocks)
        assertEquals(listOf("first\nline", "two", "three", "end"), leaves.map { it.text })
        assertEquals(listOf(0, 1, 0, 1, 0, 0), leaves[2].path)
        assertEquals(listOf(1), leaves.last().path)
    }

    @Test
    fun fencedCodeKeepsSourceAndDetectsOnlyExactDirectiveTokens() {
        val source = "````HtM preview linenos\n```\n<b>html</b>\n````\n~~~Mermaid extra\nA-->B\n~~~"
        val blocks = NativeMarkdown.parse(source)
        assertEquals(MarkdownBlock.Code("htm", "```\n<b>html</b>", FenceDirective.HTML_AUTO), blocks[0])
        assertEquals(MarkdownBlock.Code("mermaid", "A-->B", FenceDirective.MERMAID), blocks[1])
        assertEquals(MarkdownBlock.Code("html", "x", FenceDirective.HTML_MANUAL), NativeMarkdown.parse("~~~html previewed\nx\n").single())
        assertEquals(MarkdownBlock.Code("text", "x"), NativeMarkdown.parse("```text mermaid\nx\n```").single())
        assertEquals(MarkdownBlock.Code(null, "**raw**"), NativeMarkdown.parse("```\n**raw**").single())
        assertTrue(NativeMarkdown.findLeaves(blocks).none { it.collapsesWhitespace })
    }

    @Test
    fun tablesExposeAlignmentCellFormattingAndSearchPaths() {
        val source = "Name | Count | Note\n:--|--:|:-:\n**a** | 1 | x<br>y\nb | 22 | `a|b`"
        val table = NativeMarkdown.parse(source).single() as MarkdownBlock.Table
        assertEquals(listOf(Alignment.LEADING, Alignment.TRAILING, Alignment.CENTER), table.alignments)
        assertEquals(listOf("Name", "Count", "Note"), table.header.map { it.plainText })
        assertTrue(table.rows[0][0].single() is MarkdownInline.Strong)
        assertEquals("x\ny", table.rows[0][2].plainText)
        assertEquals("a|b", table.rows[1][2].plainText)
        val leaves = NativeMarkdown.findLeaves(listOf(table))
        assertEquals(9, leaves.size)
        assertEquals(listOf(0, 2, 2), leaves.last().path)
        assertEquals(table, NativeMarkdown.parse(WideBlockHeuristics.markdownTable(table)).single())
    }

    @Test
    fun tableCopyPreservesEscapesBackticksAndLinks() {
        val source = "| A | B |\n| --- | :---: |\n| `` `a\\|b` `` | [site](https://example.org) |\n| &amp;copy; | \\*x\\* |"
        val table = NativeMarkdown.parse(source).single() as MarkdownBlock.Table
        val copied = WideBlockHeuristics.markdownTable(table)
        assertEquals(source.replace("(https://example.org)", "(<https://example.org>)"), copied)
        assertEquals(table, NativeMarkdown.parse(copied).single())
    }

    @Test
    fun imagesArePlaceholdersWithSearchableAltTextAndRulesHaveNoLeaf() {
        val blocks = NativeMarkdown.parse("Before ![chart](img.png) after\n\n---\n\nend")
        assertEquals(MarkdownBlock.Image("img.png", "chart"), blocks[1])
        val leaves = NativeMarkdown.findLeaves(blocks)
        assertEquals(listOf("Before ", "chart", " after", "end"), leaves.map { it.text })
        assertEquals(listOf(4), leaves.last().path)
    }

    @Test
    fun defaultWrapDependsOnTheFirstLanguageTokenAndDrawingCharacters() {
        for (language in listOf(null, "", "Text", "TXT", "MARKDOWN linenos", " output\tstuff", "doc")) {
            assertTrue(WideBlockHeuristics.shouldDefaultWrap(language, "word → word"))
        }
        assertFalse(WideBlockHeuristics.shouldDefaultWrap("kotlin text", "word"))
        assertFalse(WideBlockHeuristics.shouldDefaultWrap(null, "folder\n└── file"))
    }

    @Test
    fun detectsCompleteBordersAndAlignmentOnDistinctLinesInDisplayColumns() {
        fun wraps(value: String) = WideBlockHeuristics.shouldDefaultWrap("text", value)
        assertFalse(wraps("  +---+===+  \r\ntext\r\n +===+ "))
        assertTrue(wraps("+---+\n| x |"))
        assertFalse(wraps("| a |\n\n| b |"))
        assertFalse(wraps("AAAAA   one\nAAA   two\nAAAAAAA   three"))
        assertTrue(wraps("a   b   c   d\na   b\nnormal"))
        assertFalse(wraps("ＩＤ               x\n서비스명           y\n后台任务部署名称   z"))
        assertTrue(wraps("ID         x\n服务名称       y\n后台任务部署名称    z"))
        assertTrue(wraps("   x   \n   x   \n   x   "))
    }

    @Test
    fun findUsesCasePreferenceAndNonOverlappingRanges() {
        assertEquals(listOf(2 until 6, 11 until 15), FindMatcher.ranges("fish", "A Fish and fish"))
        assertEquals(listOf(2 until 6), FindMatcher.ranges("Fish", "A Fish and fish", caseSensitive = true))
        assertEquals(listOf(0 until 2, 2 until 4), FindMatcher.ranges("aa", "aaaaa"))
        assertTrue(FindMatcher.ranges("", "x").isEmpty())
        assertTrue(FindMatcher.ranges("x", "").isEmpty())
    }

    @Test
    fun findMapsCollapsedWhitespaceToOriginalProseButSearchesCodeLiterally() {
        assertEquals(listOf(0 until 5), FindMatcher.ranges("a\u00a0 b", "a\n  b"))
        assertEquals(listOf(0 until 4), FindMatcher.ranges("a ", "a   b"))
        assertTrue(FindMatcher.ranges("a b", "a  b", collapsesWhitespace = false).isEmpty())
        assertTrue(FindMatcher.ranges("a b", "a\nb", collapsesWhitespace = false).isEmpty())
        assertEquals(listOf(0 until 3), FindMatcher.ranges("a  b", "a b", collapsesWhitespace = false))
    }

    @Test
    fun findSpansFormattingAndKeepsComposeOffsetsAcrossEmojiAndCombiningMarks() {
        val leaf = NativeMarkdown.findLeaves(NativeMarkdown.parse("👍🏽 **hello** [world](./doc)")).single()
        val range = FindMatcher.ranges("HELLO world", leaf.text).single()
        assertEquals(5 until 16, range)
        assertEquals("hello world", leaf.text.substring(range))
        assertEquals(listOf(3 until 5, 6 until 7), FindMatcher.ranges("é", "cafe\u0301 é"))
        assertEquals(listOf(0 until 3), FindMatcher.ranges("é\u0301", "e\u0301\u0301"))
        assertTrue(FindMatcher.ranges("é", "e\u0301\u0301").isEmpty())
        assertEquals(listOf(1 until 2), FindMatcher.ranges("x", "İx"))
    }

    @Test
    fun findCapsLargeResultSets() {
        assertEquals(50_000, FindMatcher.ranges("a", "a".repeat(51_000)).size)
    }
}
