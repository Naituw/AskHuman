package com.naituw.humaninloop.android.webview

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
}
