package com.naituw.humaninloop.android.webview

import com.naituw.humaninloop.markdown.InlineRefKey
import com.naituw.humaninloop.markdown.LinkAction
import com.naituw.humaninloop.protocol.AssetRef
import com.naituw.humaninloop.protocol.HtmlAnnotationEntry
import com.naituw.humaninloop.protocol.HtmlRect
import com.naituw.humaninloop.protocol.InlineAssetRef
import com.naituw.humaninloop.protocol.InlineAssetStatus
import com.naituw.humaninloop.protocol.MAX_ANNOTATIONS
import com.naituw.humaninloop.protocol.MAX_TOTAL_ANNOTATIONS
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class WebSecurityPolicyTest {
    private fun classify(url: String, ids: Set<String> = emptySet()) = WebSecurityPolicy.classify(url, ids)

    @Test
    fun mainDocumentAloneCanUseTheBridge() {
        assertTrue(WebSecurityPolicy.acceptsMessage(APP_ORIGIN, true))
        assertFalse(WebSecurityPolicy.acceptsMessage(APP_ORIGIN, false))
        for (origin in listOf(
            HTML_SANDBOX_ORIGIN, INLINE_IMAGE_ORIGIN, "null", "$APP_ORIGIN/", "$APP_ORIGIN:443",
            "$APP_ORIGIN.evil.invalid", "$APP_ORIGIN@evil.invalid", "http://appassets.askhuman.invalid",
        )) {
            assertFalse(origin, WebSecurityPolicy.acceptsMessage(origin, true))
            assertFalse(origin, WebSecurityPolicy.acceptsMessage(origin, false))
        }
    }

    @Test
    fun onlyPackagedPathsAndSandboxTokensAreCandidatesForLocalLookup() {
        for (url in listOf(
            APP_BASE_URL, DIAGRAM_URL, SOURCE_URL, "$APP_ORIGIN/web-markdown/markdown-it.min.js",
            "$APP_ORIGIN/html-annotator/annotator.js",
        )) {
            assertEquals(WebResource.AppAsset, classify(url))
        }
        assertEquals(WebResource.Sandbox("h-T_1"), classify("${HTML_SANDBOX_BASE}h-T_1"))
    }

    @Test
    fun sourceSelectionsPreserveLineAndOverlapIdsAndClearInvalidRanges() {
        fun selection(start: Int, end: Int, quote: String) = SourceSelection.parse(buildJsonObject {
            put("start", start)
            put("end", end)
            put("quote", quote)
            put("lineStart", 2)
            put("lineEnd", 4)
            put("overlapId", 7)
        })
        assertEquals(SourceSelection(3, 12, "a b", 2, 4, 7), selection(3, 12, "a b"))
        assertNull(SourceSelection.parse(buildJsonObject { put("quote", JsonNull) }))
        assertNull(selection(0, 1, " "))
        assertNull(selection(-1, 1, "a"))
        assertNull(selection(1, 1, "a"))
        assertNull(selection(2, 1, "a"))
    }

    @Test
    fun everythingElseIsDeniedEvenWithARegisteredImage() {
        for (url in listOf(
            "https://example.invalid", "http://localhost:8080", "https://127.0.0.1", "about:blank",
            "file:///android_asset/WebMarkdown/index.html", "content://images/a", "javascript:alert(1)",
            "data:text/html,hi", "askhuman://todo/123", "askhuman://agent/codex:abcd1234",
            "$APP_ORIGIN.evil.invalid/web-markdown/index.html",
            "$APP_ORIGIN@evil.invalid/web-markdown/index.html", "$APP_ORIGIN/other/index.html",
            "$APP_ORIGIN/web-markdown/../index.html", "$APP_ORIGIN/web-markdown/%2e%2e%2fsecret",
            HTML_SANDBOX_BASE, "${HTML_SANDBOX_BASE}token/path", "${HTML_SANDBOX_BASE}token?key=x",
            "${HTML_SANDBOX_BASE}token#fragment", "${HTML_SANDBOX_BASE}${"a".repeat(65)}",
        )) {
            assertEquals(url, WebResource.Denied, classify(url, setOf("a")))
        }
    }

    @Test
    fun imageAuthorizationUsesFileImageIdsAndNeverReferenceKeys() {
        val image = AssetRef("pic_1-a", "pic.png", 8uL, "image/png", true)
        val refs = listOf(
            InlineAssetRef(listOf("ref"), InlineAssetStatus.FILE, image),
            InlineAssetRef(listOf("missing"), InlineAssetStatus.MISSING, image.copy(assetId = "gone")),
            InlineAssetRef(listOf("text"), InlineAssetStatus.FILE, image.copy(assetId = "doc", isImage = false)),
        )
        val ids = WebMarkdownOptions(inlineRefs = refs).authorizedAssetIds
        assertEquals(setOf("pic_1-a"), ids)
        assertEquals(WebResource.Image("pic_1-a"), classify("${INLINE_IMAGE_BASE}pic_1-a", ids))
        assertEquals(WebResource.Image("pic_1-a"), classify("${INLINE_IMAGE_BASE}pic_1-a?v=9", ids))
        assertEquals(WebResource.Denied, classify("${INLINE_IMAGE_BASE}pic_1-a"))
        for (id in listOf("ref", "missing", "text", "gone", "doc", "other")) {
            assertEquals(WebResource.Denied, classify(INLINE_IMAGE_BASE + id, ids))
        }
    }

    @Test
    fun inlineJpegThumbnailsUseStandardPaddedBase64InRenderOptions() {
        for ((wire, expected) in listOf(
            "_9j_-w" to "/9j/+w==",
            "_9j_-_8" to "/9j/+/8=",
            "_9j_" to "/9j/",
            "/9j/+w==" to "/9j/+w==",
            "YWI" to "YWI=",
        )) {
            val image = AssetRef("pic", "pic.jpg", 8uL, "image/jpeg", true, thumb = wire)
            val ref = InlineAssetRef(listOf("key"), InlineAssetStatus.FILE, image)
            val options = WebMarkdownOptions(inlineRefs = listOf(ref))
            val script = MarkdownInput("![pic](pic.jpg)", options, 320, false, false)
                .renderScript(RenderId(1, 1), ImageViewport(), MarkdownAnnotations())
            assertTrue(wire, "\"thumbnail\":\"$expected\"" in script)
        }
    }

    @Test
    fun attachmentLinksResolveRelativeHrefsByKeyAndPreserveLineRanges() {
        val attachment = WebMarkdownOptions(attachmentLinks = true)
        val href = "docs/My%20Guide.md?version=1#L4-L6"
        val path = "docs/My Guide.md"
        val key = InlineRefKey.computeRefKey(path)
        val action = LinkAction.LocalFile(path, 4L, 6L, key)
        assertEquals(action, attachment.classifyInlineLink(href))
        assertTrue(WebMarkdownOptions().classifyInlineLink(href) is LinkAction.Rejected)
        val registered = InlineAssetRef(listOf(key), InlineAssetStatus.FILE)
        assertEquals(action, WebMarkdownOptions(inlineRefs = listOf(registered)).classifyInlineLink(href))

        val sibling = "../guide.md"
        assertEquals(
            LinkAction.LocalFile(sibling, null, null, InlineRefKey.computeRefKey(sibling)),
            attachment.classifyInlineLink(sibling),
        )
        assertTrue(WebMarkdownOptions().classifyInlineLink(sibling) is LinkAction.Rejected)
    }

    @Test
    fun onlyProjectAttachmentsResolveDrivePathsWithoutRegisteredKeys() {
        val options = WebMarkdownOptions(attachmentLinks = true, projectFileLinks = true)
        for ((href, path) in listOf(
            "C:/docs/report.md" to "C:/docs/report.md",
            """C:\work\.env""" to """C:\work\.env""",
            "C:%5Cwork%5C.github%5Cetc" to """C:\work\.github\etc""",
        )) {
            assertEquals(
                LinkAction.LocalFile(path, 4L, 6L, InlineRefKey.computeRefKey(path)),
                options.classifyInlineLink("$href#L4-L6"),
            )
            assertTrue(href, options.copy(attachmentLinks = false).classifyInlineLink(href) is LinkAction.Rejected)
            assertTrue(href, options.copy(projectFileLinks = false).classifyInlineLink(href) is LinkAction.Rejected)
        }
        for (href in listOf(
            "C:report.md", "x://example.invalid/doc", "x:%5C%5Cserver%5Cdoc", """\\server\share\doc""",
            "file:///C:/docs/report.md", "content://provider/doc", "javascript:42", "C:/a%00b",
        )) {
            assertTrue(href, options.classifyInlineLink(href) is LinkAction.Rejected)
        }
    }

    @Test
    fun attachmentModeDoesNotGrantSchemesOrUnregisteredRootedPaths() {
        for (enabled in listOf(false, true)) {
            val options = WebMarkdownOptions(attachmentLinks = enabled)
            for (href in listOf(
                "JaVaScRiPt:alert(1)", "javascript:42", "java%73cript%3Aalert(1)", "data:text/html,hi",
                "file:///tmp/secret", "content://provider/doc", "//example.invalid/x", "%2Fprivate",
                "/private", "~/private", "C:/private", "a%00b",
            )) {
                assertTrue(href, options.classifyInlineLink(href) is LinkAction.Rejected)
            }
            assertEquals(LinkAction.TodoRef("task"), options.classifyInlineLink("askhuman://todo/task"))
            assertEquals(
                LinkAction.AgentRef("codex:0195a1b2-3c4d-7e8f", "codex", "0195a1b2-3c4d-7e8f"),
                options.classifyInlineLink("askhuman://agent/codex:0195a1b2-3c4d-7e8f"),
            )
            assertEquals(
                LinkAction.AgentRef("antigravity:AbCd_1234", "antigravity", "AbCd_1234"),
                options.classifyInlineLink("  ASKHUMAN://AGENT/AntiGravity:AbCd_1234  "),
            )
            for (badAgent in listOf(
                "askhuman://agent/",
                "askhuman://agent/unknown:abcd1234",
                "askhuman://agent/codex:abc",
                "askhuman://agent/codex:a..b",
                "askhuman://agent/codex:abcd/efgh",
                "askhuman://agent/codex:abcd?x=1",
                "askhuman://agent/codex:abcd#frag",
                "askhuman://agent/codex:abcd:efgh",
            )) {
                assertTrue(badAgent, options.classifyInlineLink(badAgent) is LinkAction.Rejected)
            }
        }
    }

    @Test
    fun pathSyntaxCannotBeAuthorizedAsAnAssetId() {
        for (suffix in listOf(
            "", ".", "..", "../a", "a/b", "a\\b", "a%2Fb", "%2e%2e", "%252F", "a#x",
            "a?v=1&url=https://example.invalid", "a?v=-1", "a?b", "a%00",
        )) {
            assertEquals(suffix, WebResource.Denied, classify(INLINE_IMAGE_BASE + suffix, setOf("a", suffix)))
        }
    }

    @Test
    fun documentsAreRevokedOnRedrawAndRelease() {
        val store = HtmlDocuments()
        val first = RenderId(1, 1)
        val next = RenderId(1, 2)
        store.reset(first)
        assertTrue(store.register(first, "token", "<p>你好</p>"))
        assertEquals("<p>你好</p>", store["token"]?.decodeToString())
        store.reset(next)
        assertNull(store["token"])
        assertFalse(store.register(first, "token", "stale revision"))
        assertFalse(store.register(RenderId(2, 2), "token", "wrong lease"))
        assertTrue(store.register(next, "token", "new"))
        store.reset()
        assertNull(store["token"])
        assertFalse(store.register(next, "token", "released"))
    }

    @Test
    fun registryBoundsMatchTheOfflineSandbox() {
        val render = RenderId(7, 3)
        val store = HtmlDocuments()
        store.reset(render)
        for (token in listOf("", "a".repeat(65), "x/y", "x%2fy", "a.b", "a?b")) {
            assertFalse(store.register(render, token, "test"))
        }
        assertFalse(store.register(render, "big", "é".repeat(256 * 1024 + 1)))
        repeat(33) { assertTrue(store.register(render, "h$it", "doc $it")) }
        assertNull(store["h0"])
        assertEquals("doc 1", store["h1"]?.decodeToString())
        assertEquals("doc 32", store["h32"]?.decodeToString())
        assertEquals("no-store", sandboxHeaders["Cache-Control"])
        assertEquals("nosniff", sandboxHeaders["X-Content-Type-Options"])
        assertEquals("no-referrer", sandboxHeaders["Referrer-Policy"])
        assertEquals(
            "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; " +
                "img-src data:; font-src data:; connect-src 'none'; media-src 'none'; " +
                "object-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'",
            sandboxHeaders["Content-Security-Policy"],
        )
    }

    @Test
    fun documentStartScriptUsesOneMainFrameChannelAndReleasesPendingReplies() {
        assertTrue("window !== window.top" in bridgeScript)
        assertTrue("window.__ahNative" in bridgeScript)
        assertTrue("window.AHConfig" in bridgeScript)
        assertTrue("inlineImageBase: \"https://inline.askhuman.invalid/img/\"" in bridgeScript)
        assertTrue("htmlSandboxBase: \"https://sandbox.askhuman.invalid/\"" in bridgeScript)
        assertTrue("window.AHHost" in bridgeScript)
        assertTrue("post(name, payload)" in bridgeScript)
        assertTrue("invoke(name, payload)" in bridgeScript)
        assertTrue("new Promise" in bridgeScript)
        assertTrue("pending.delete(id)" in bridgeScript)
        assertTrue("pending.clear()" in bridgeScript)
        assertTrue("AHHost.post('openLink'" in bridgeScript)
    }

    @Test
    fun renderUsesJsonLiteralsAndPreservesTheDocumentIdentity() {
        val source = "\"\n'); window.invalid = true; //"
        val input = MarkdownInput(source, WebMarkdownOptions(todoRefs = mapOf("abc" to "done")), 320, true, false)
        val script = input.renderScript(
            RenderId(20, 4), ImageViewport(50, 220),
            MarkdownAnnotations(notes = listOf(MarkdownNote(3, 2, 7, "hello"))),
        )
        assertTrue(script.startsWith("AHHost.bind(20, 4); AH.render(${JsonPrimitive(source)}, "))
        assertTrue("\"lease\":20,\"rev\":4" in script)
        assertTrue("\"viewportWidth\":320" in script)
        assertTrue("\"viewport\":[50,220]" in script)
        assertTrue("\"todoRefs\":{\"abc\":\"done\"}" in script)
        assertTrue("\"notes\":[{\"id\":3,\"start\":2,\"end\":7,\"quote\":\"hello\"}]" in script)
    }

    @Test
    fun renderSerializesAgentRefsAndLocalizedAgentStrings() {
        val options = WebMarkdownOptions(
            agentRefs = mapOf(
                "codex:0195a1b2-3c4d-7e8f" to AgentRefRenderEntry(
                    agentKind = "codex",
                    title = "Fix login test",
                    state = "working",
                    resolvedId = "codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
                    ambiguous = false,
                ),
                "claude:abcd" to AgentRefRenderEntry(
                    agentKind = "claude",
                    title = null,
                    state = "gone",
                    resolvedId = null,
                    ambiguous = true,
                ),
            ),
            strings = mapOf(
                "agentWorking" to "Working",
                "agentWaiting" to "Waiting for your reply",
                "agentIdle" to "Idle",
                "agentEnded" to "Ended",
                "agentGone" to "Session not found",
                "agentAmbiguous" to "Ambiguous session reference",
            ),
        )
        val enScript = MarkdownInput("See [Fix](askhuman://agent/codex:0195a1b2-3c4d-7e8f)", options, 360, false, false)
            .renderScript(RenderId(2, 1), ImageViewport(), MarkdownAnnotations())
        val expectedAgentRefs = "\"agentRefs\":{" +
            "\"codex:0195a1b2-3c4d-7e8f\":{" +
            "\"agentKind\":\"codex\"," +
            "\"title\":\"Fix login test\"," +
            "\"state\":\"working\"," +
            "\"resolvedId\":\"codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b\"," +
            "\"ambiguous\":false}," +
            "\"claude:abcd\":{" +
            "\"agentKind\":\"claude\"," +
            "\"title\":null," +
            "\"state\":\"gone\"," +
            "\"resolvedId\":null," +
            "\"ambiguous\":true}}"
        assertTrue(expectedAgentRefs in enScript)
        for (pair in listOf(
            "\"agentWorking\":\"Working\"",
            "\"agentWaiting\":\"Waiting for your reply\"",
            "\"agentIdle\":\"Idle\"",
            "\"agentEnded\":\"Ended\"",
            "\"agentGone\":\"Session not found\"",
            "\"agentAmbiguous\":\"Ambiguous session reference\"",
        )) {
            assertTrue(pair, pair in enScript)
        }

        val zhScript = MarkdownInput("正文", WebMarkdownOptions(), 360, false, chinese = true)
            .renderScript(RenderId(3, 1), ImageViewport(), MarkdownAnnotations())
        for (pair in listOf(
            "\"agentWorking\":\"工作中\"",
            "\"agentWaiting\":\"等待你回复\"",
            "\"agentIdle\":\"空闲\"",
            "\"agentEnded\":\"已结束\"",
            "\"agentGone\":\"未找到该会话\"",
            "\"agentAmbiguous\":\"会话引用有歧义\"",
        )) {
            assertTrue(pair, pair in zhScript)
        }
    }

    @Test
    fun annotationLimitsAndSandboxDataAreScopedToTheTarget() {
        val notes = List(MAX_ANNOTATIONS) { MarkdownNote(it, 0, 1, "a") }
        val message = MarkdownAnnotations(enabled = true, notes = notes)
        assertFalse(message.canAdd("a"))
        assertTrue(message.copy(attachment = true).canAdd("a"))
        assertFalse(message.copy(attachment = true, totalCount = MAX_TOTAL_ANNOTATIONS).canAdd("a"))
        val entry = HtmlAnnotationEntry.Element(4, "title", "h1", HtmlRect(0, 0, 10, 5), note = "private")
        val sync = HtmlAnnotationState(entries = listOf(entry)).sync().toString()
        assertTrue("\"kind\":\"element\"" in sync)
        assertTrue("\"id\":\"4\"" in sync)
        assertFalse("private" in sync)
    }
}
