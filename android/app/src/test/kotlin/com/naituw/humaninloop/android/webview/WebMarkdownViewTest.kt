package com.naituw.humaninloop.android.webview

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.LinkAnnotation
import com.naituw.humaninloop.android.ui.request.documentRefs
import com.naituw.humaninloop.android.ui.request.highlightMatches
import com.naituw.humaninloop.markdown.FindMatcher
import com.naituw.humaninloop.markdown.InlineRefKey
import com.naituw.humaninloop.markdown.LinkAction
import com.naituw.humaninloop.markdown.LinkPolicy
import com.naituw.humaninloop.protocol.InlineAssetRef
import com.naituw.humaninloop.protocol.InlineAssetStatus
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class WebMarkdownViewTest {
    @Test
    fun onlyAgentRefsCanChangeWithoutRedrawingTheDocument() {
        val original = MarkdownInput("text", WebMarkdownOptions(), 360, dark = false, chinese = false)
        val entry = AgentRefRenderEntry("codex", null, "working", null)
        val next = original.copy(options = original.options.copy(agentRefs = mapOf("codex:abcd" to entry)))
        assertTrue(original.sameDocumentAs(next))
        assertTrue(next.sameDocumentAs(original))
        for (changed in listOf(
            next.copy(source = "other"), next.copy(width = 320), next.copy(dark = true),
            next.copy(chinese = true), next.copy(fontScale = 1.2f),
            next.copy(options = next.options.copy(todoRefs = mapOf("task" to "done"))),
            next.copy(options = next.options.copy(tableSurface = "card")),
        )) assertTrue(!original.sameDocumentAs(changed))
    }

    @Test
    fun agentRefUpdatesUseTheSameJsonAsRender() {
        val entry = AgentRefRenderEntry("codex", "A \"title\"\n", "idle", null)
        val input = MarkdownInput("text", WebMarkdownOptions(), 360, dark = false, chinese = false)
        assertEquals("AH.updateAgentRefs({})", input.updateAgentRefsScript())
        val next = input.copy(options = input.options.copy(agentRefs = mapOf("codex:abcd" to entry)))
        val json = """{"codex:abcd":{"agentKind":"codex","title":"A \"title\"\n","state":"idle","resolvedId":null,"ambiguous":false}}"""
        assertEquals("AH.updateAgentRefs($json)", next.updateAgentRefsScript())
        assertTrue(next.renderScript(RenderId(1, 1), ImageViewport(), MarkdownAnnotations()).contains("\"agentRefs\":$json"))
    }

    @Test
    fun cachedHeightUsesWidthAndRoundedFontScalePercent() {
        val source = "Sized text"
        WebHeights.put(90, source, 360, 1f)
        WebHeights.put(130, source, 360, 1.25f)
        WebHeights.put(155, source, 280, 1f)

        assertEquals(90, WebHeights.get(source, 360, 1f))
        assertEquals(130, WebHeights.get(source, 360, 1.251f))
        assertEquals(155, WebHeights.get(source, 280, 1f))
    }

    @Test
    fun unknownLayoutUsesTheMostRecentHeightForTheSameSource() {
        val source = "Rotated text"
        WebHeights.put(170, source, 320, 1f)
        WebHeights.put(120, source, 480, 1f)
        WebHeights.put(80, "Different text", 480, 1f)

        assertEquals(120, WebHeights.get(source, 384, 1.2f))
        assertEquals(170, WebHeights.get(source, 320, 1f))
        assertEquals(170, WebHeights.get(source, 0, 1f))
        assertNull(WebHeights.get("Unseen text", 480, 1f))
    }

    @Test
    fun onlyAnExactMermaidLayoutReservesHeightWhileDrawing() {
        val source = "```mermaid\nflowchart LR\nA --> B\n```"
        val input = MarkdownInput(source, WebMarkdownOptions(), 360, dark = false, chinese = false)
        assertEquals(0, WebHeights.mermaidHeightFloor(input))
        WebHeights.put(310, source, 360, 1f)
        WebHeights.put(120, "Plain text", 360, 1f)

        assertEquals(310, WebHeights.mermaidHeightFloor(input))
        assertEquals(0, WebHeights.mermaidHeightFloor(input.copy(width = 480)))
        assertEquals(0, WebHeights.mermaidHeightFloor(input.copy(fontScale = 1.25f)))
        assertEquals(0, WebHeights.mermaidHeightFloor(input.copy(source = "Plain text")))
    }

    @Test
    fun onlyDocumentImagesWithANonemptyRefKeySignalAnImageTap() {
        val href = "picture.jpg"
        val key = InlineRefKey.computeRefKey(href)
        val document = WebMarkdownOptions(attachmentLinks = true)
        val project = WebMarkdownOptions(inlineRefs = listOf(InlineAssetRef(listOf(key), InlineAssetStatus.FILE)))
        val taps = mutableListOf<Boolean>()
        val callbacks = WebMarkdownCallbacks(
            onLink = { error("Unexpected link") },
            onOpenInlineAsset = { _, _ -> error("Unexpected legacy callback") },
            onInlineAssetTap = { action, image ->
                assertEquals(key, action.refKey)
                taps.add(image)
            },
        )
        fun fields(ref: String) = buildJsonObject {
            put("href", href)
            put("refKey", ref)
        }

        callbacks.openInlineAsset(document, fields(key))
        callbacks.openInlineAsset(document, fields(""))
        callbacks.openInlineAsset(project, fields(key))
        assertEquals(listOf(true, false, false), taps)
    }

    @Test
    fun inlineAssetFallsBackToLegacyRectAndLinkHandlers() {
        val options = WebMarkdownOptions(attachmentLinks = true)
        val rect = buildJsonObject { put("x", 20) }
        val fields = buildJsonObject {
            put("href", "guide.md")
            put("rect", rect)
        }
        val links = mutableListOf<LinkAction>()
        val legacy = WebMarkdownCallbacks(
            onLink = { error("Unexpected link") },
            onOpenInlineAsset = { action, bounds ->
                assertEquals(rect, bounds)
                links.add(action)
            },
        )
        legacy.openInlineAsset(options, fields)
        WebMarkdownCallbacks(onLink = { links.add(it) }).openInlineAsset(options, fields)
        WebMarkdownCallbacks(
            onLink = { links.add(it) },
            onInlineAssetTap = { _, _ -> error("Unregistered asset") },
        ).openInlineAsset(WebMarkdownOptions(), fields)
        val guide = options.classifyInlineLink("guide.md")
        assertEquals(listOf(guide, guide, WebMarkdownOptions().classifyInlineLink("guide.md")), links)
    }

    @Test
    fun evictionKeepsTheTwoHundredMostRecentlyUsedLayouts() {
        repeat(200) { WebHeights.put(100 + it, "Page $it", 320, 1f) }
        assertEquals(100, WebHeights.get("Page 0", 320, 1f))
        WebHeights.put(300, "Page 200", 320, 1f)

        assertNull(WebHeights.get("Page 1", 320, 1f))
        assertEquals(100, WebHeights.get("Page 0", 320, 1f))
        assertEquals(300, WebHeights.get("Page 200", 320, 1f))
    }

    @Test
    fun renderPropagatesTheConfiguredScaleAndResetsItForDefaultText() {
        val input = MarkdownInput("正文", WebMarkdownOptions(), 384, dark = true, chinese = true)
        fun script(value: MarkdownInput) =
            value.renderScript(RenderId(1, 1), ImageViewport(), MarkdownAnnotations())

        assertTrue("AHHost.setFontScale(1.25)" in script(input.copy(fontScale = 1.25f)))
        assertTrue("AHHost.setFontScale(1.0)" in script(input))
    }

    @Test
    fun documentRefsPreservesOrderAndExcludesCodeAndNonLocalImages() {
        val md = """
            ![A][first]
            ![Remote](https://example.invalid/r.png)
            ![Data](data:image/png;base64,AAAA)
            `![Ignored][first]`
            ![B](dir/b.png)
            ![Windows](<C:\work\.images\frame.avif>)
            ![Scheme](x://example.invalid/image.avif)
            ![trace](chart.png)
            See [trace](trace.csv).

            ```
            ![CodeBlock][first]
            ```

            [first]: a.png
            [trace]: trace.csv
        """.trimIndent()
        val links = documentRefs(md, projectFileLinks = false)
        val firstKey = InlineRefKey.computeRefKey("a.png")
        val bKey = InlineRefKey.computeRefKey("dir/b.png")
        val chartKey = InlineRefKey.computeRefKey("chart.png")
        val traceKey = InlineRefKey.computeRefKey("trace.csv")

        assertEquals(listOf(firstKey, bKey, chartKey), links.imageRefKeys.toList())
        val project = documentRefs(md, projectFileLinks = true)
        val windowsKey = InlineRefKey.computeRefKey("""C:\work\.images\frame.avif""")
        assertEquals(listOf(firstKey, bKey, windowsKey, chartKey), project.imageRefKeys.toList())
        assertEquals("frame.avif", project.imageDisplayNames[windowsKey])
        assertEquals("a.png", links.imageDisplayNames[firstKey])
        assertEquals("b.png", links.imageDisplayNames[bKey])
        assertTrue(traceKey in links.linkRefKeys)
        assertTrue(traceKey !in links.imageRefKeys)
    }

    @Test
    fun inlineMarkdownRendersAgentAndTodoRefsWithoutLeakingUrlsAndPreservesSearchAndLinks() {
        val source = "Review [Old label](askhuman://agent/codex:0195a1b2-3c4d-7e8f), " +
            "[Ambiguous](askhuman://agent/claude:abcd), " +
            "[Ship fix](askhuman://todo/t1), and [Bad](askhuman://agent/unknown:abcd1234)?"
        val agentRefs = mapOf(
            "codex:0195a1b2-3c4d-7e8f" to AgentRefRenderEntry(
                agentKind = "codex",
                title = "Latest live title",
                state = "working",
                resolvedId = "codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
                ambiguous = false,
            ),
            "claude:abcd" to AgentRefRenderEntry(
                agentKind = "claude",
                title = "Must not show",
                state = "gone",
                resolvedId = null,
                ambiguous = true,
            ),
        )
        val clicked = mutableListOf<String>()
        val annotated = buildNativeMarkdownText(
            source = source,
            accent = Color.Blue,
            muted = Color.Gray,
            agentRefs = agentRefs,
            todoRefs = mapOf("t1" to "pending"),
            onLink = { clicked.add(it) },
        )

        assertEquals("Review Latest live title, Ambiguous, Ship fix, and Bad?", annotated.text)
        assertTrue("askhuman://" !in annotated.text)

        val hits = FindMatcher.ranges("live title", annotated.text)
        assertEquals(1, hits.size)
        val highlighted = highlightMatches(annotated, hits, active = 0)
        assertEquals(annotated.text, highlighted.text)

        val linkRanges = highlighted.getLinkAnnotations(0, highlighted.length)
        assertEquals(4, linkRanges.size)
        linkRanges.forEach { range ->
            val clickable = range.item as LinkAnnotation.Clickable
            clickable.linkInteractionListener?.onClick(clickable)
        }
        assertEquals(
            listOf(
                LinkAction.AgentRef("codex:0195a1b2-3c4d-7e8f", "codex", "0195a1b2-3c4d-7e8f"),
                LinkAction.AgentRef("claude:abcd", "claude", "abcd"),
                LinkAction.TodoRef("t1"),
                LinkAction.Rejected("Invalid internal reference"),
            ),
            clicked.map { LinkPolicy.classify(it) },
        )
    }
}
