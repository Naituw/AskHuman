package com.naituw.humaninloop.android.webview

import com.naituw.humaninloop.android.ui.request.documentRefs
import com.naituw.humaninloop.markdown.InlineRefKey
import com.naituw.humaninloop.markdown.LinkAction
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
}
