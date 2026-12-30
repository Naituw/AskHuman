package com.naituw.humaninloop.mock

import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.markdown.InlineRefKey
import com.naituw.humaninloop.markdown.PreviewLine
import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.*
import com.naituw.humaninloop.transport.MqttTransportVia
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.util.zip.CRC32
import java.util.zip.DeflaterOutputStream

/** Ready to render without a coroutine, Android context, network, or clock advance. */
object MockScenarios {
    const val STUDIO = "aaaaaaaaaaaaaaaaaaaaaaaaaa"
    const val LAPTOP = "bbbbbbbbbbbbbbbbbbbbbbbbba"
    const val PROJECT = "sample"
    const val REVIEW = "codex:review"
    const val BUILD = "claude:build"
    const val PREVIEW = "cursor:preview"
    const val BENCH = "grok:bench"
    const val SHIP = "antigravity:ship"

    val caps = Caps(
        true, true, true, bgMqttPush = true, pushProbe = true, unifiedPush = true, trafficUsage = true, taskSkills = true,
        todos = true, answerTodos = true, away = true, annotations = true, attachmentAnnotations = true,
        htmlAnnotations = true, notes = true, batchNoteAck = true, sessionHistory = true, historyPictures = true,
        leanAgents = true, binary = true, assetPreview = true, htmlBlocks = true, attachmentLinks = true,
        attachmentImages = true, inlineAssets = true, messageRefs = true, agentRefs = true, sessionMarks = true,
    )

    internal val files = mapOf(
        "report" to "# Cold launch\n\nFirst display improved by **32%**.\n\n![Cold launch screenshot](cold-launch.png)\n\nSee [trace](trace.csv) for details.".encodeToByteArray(),
        "trace" to "run,before_ms,after_ms\n1,710,480\n2,682,456\n".encodeToByteArray(),
        "chart" to """<svg xmlns="http://www.w3.org/2000/svg" width="320" height="144">
            <rect width="320" height="144" fill="#f6f8ff"/>
            <path stroke="#4963d8" stroke-width="24" d="M32 41H284"/>
            <path stroke="#16866f" stroke-width="24" d="M32 98H202"/>
        </svg>""".trimIndent().encodeToByteArray(),
        "shot-launch" to samplePng(180, 120, 0x1D, 0x68, 0xD8, 0x66, 0xA6, 0xFF),
        "shot-flame" to samplePng(180, 120, 0x16, 0x86, 0x6F, 0x4A, 0xDE, 0x80),
        "shot-memory" to samplePng(180, 120, 0xB4, 0x53, 0x09, 0xFB, 0xBF, 0x24),
        "hist:baseline:0" to samplePng(180, 120, 0x1D, 0x68, 0xD8, 0x66, 0xA6, 0xFF),
        "hist:baseline:1" to samplePng(180, 120, 0x16, 0x86, 0x6F, 0x4A, 0xDE, 0x80),
        "summary-pdf" to samplePdf(
            listOf(
                "Cold launch benchmark summary" to listOf(
                    "First display: 710 ms -> 480 ms (-32%)",
                    "Ready for input: 820 ms -> 610 ms (-26%)",
                    "Deferred index warm-up after first paint",
                ),
                "Warm cache & memory profile" to listOf(
                    "Peak RSS during cold launch: 142 MB",
                    "WebView shell prewarmed at display width",
                    "Image gallery cache bounded to 3 adjacent pages",
                ),
                "Rollout verification checklist" to listOf(
                    "1. Verify canary devices across API 29 - 35",
                    "2. Confirm offline queue & draft persistence",
                    "3. Monitor crash-free sessions for 48 hours",
                ),
            ),
        ),
    )
    internal val traceKey = InlineRefKey.computeRefKey("trace.csv")
    internal val trace = file("trace", "trace.csv", "text/csv")
    internal val launchKey = InlineRefKey.computeRefKey("cold-launch.png")
    internal val launchImage = file("shot-launch", "cold-launch.png", "image/png", preview = true)
    private fun file(id: String, name: String, mime: String, preview: Boolean = false): AssetRef {
        val bytes = files.getValue(id)
        val isRasterImage = mime == "image/png" || mime == "image/jpeg" || mime == "image/webp"
        return AssetRef(
            assetId = id,
            name = name,
            size = bytes.size.toULong(),
            mime = mime,
            isImage = mime.startsWith("image/"),
            thumb = if (isRasterImage) encodeBase64Url(bytes) else null,
            preview = preview,
            projectFileLinks = id == "report",
            sha256 = sha256Hex(bytes),
        )
    }

    // Generates a valid minimal 24-bit RGB PNG with a crisp two-tone diagonal/bar pattern for demo & E2E verification.
    private fun samplePng(w: Int, h: Int, r1: Int, g1: Int, b1: Int, r2: Int, g2: Int, b2: Int): ByteArray {
        val raw = ByteArrayOutputStream(h * (1 + w * 3))
        for (y in 0 until h) {
            raw.write(0) // filter type None
            for (x in 0 until w) {
                val band = ((x / 18 + y / 18) % 2 == 0) || (y in (h / 3)..(h * 2 / 3) && x in (w / 5)..(w * 4 / 5))
                if (band) {
                    raw.write(r1); raw.write(g1); raw.write(b1)
                } else {
                    raw.write(r2); raw.write(g2); raw.write(b2)
                }
            }
        }
        val compressed = ByteArrayOutputStream().also { out ->
            DeflaterOutputStream(out).use { it.write(raw.toByteArray()) }
        }.toByteArray()
        val png = ByteArrayOutputStream()
        png.write(byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A))
        fun chunk(type: String, data: ByteArray) {
            val header = DataOutputStream(png)
            header.writeInt(data.size)
            val tag = type.toByteArray(Charsets.US_ASCII)
            png.write(tag)
            png.write(data)
            val crc = CRC32().apply { update(tag); update(data) }.value
            header.writeInt(crc.toInt())
        }
        val ihdr = ByteArrayOutputStream().also { out ->
            DataOutputStream(out).apply {
                writeInt(w); writeInt(h)
                writeByte(8) // bit depth
                writeByte(2) // RGB
                writeByte(0); writeByte(0); writeByte(0)
            }
        }.toByteArray()
        chunk("IHDR", ihdr)
        chunk("IDAT", compressed)
        chunk("IEND", ByteArray(0))
        return png.toByteArray()
    }

    // Generates a valid multi-page PDF 1.4 document decodable by Android PdfRenderer.
    private fun samplePdf(pages: List<Pair<String, List<String>>>): ByteArray {
        fun escape(text: String) = text.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)")
        val fontId = 3 + pages.size * 2
        val kidRefs = pages.indices.joinToString(" ") { "${3 + it * 2} 0 R" }
        val objects = mutableListOf(
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
            "2 0 obj\n<< /Type /Pages /Kids [$kidRefs] /Count ${pages.size} >>\nendobj\n",
        )
        pages.forEachIndexed { index, (heading, lines) ->
            val pageId = 3 + index * 2
            val contentId = pageId + 1
            val stream = buildString {
                append("0.18 0.24 0.36 rg 36 520 348 2 re f\n")
                append("0.10 0.12 0.16 rg\n")
                append("BT /F1 18 Tf 36 536 Td (${escape(heading)}) Tj ET\n")
                lines.forEachIndexed { lineIdx, line ->
                    val y = 486 - lineIdx * 28
                    append("BT /F1 12 Tf 36 $y Td (${escape(line)}) Tj ET\n")
                }
                append("0.45 0.48 0.54 rg\n")
                append("BT /F1 10 Tf 36 32 Td (SampleApp Benchmark Report - Page ${index + 1} of ${pages.size}) Tj ET\n")
            }
            objects.add(
                "$pageId 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 420 595] /Contents $contentId 0 R " +
                    "/Resources << /Font << /F1 $fontId 0 R >> >> >>\nendobj\n",
            )
            objects.add("$contentId 0 obj\n<< /Length ${stream.length} >>\nstream\n$stream\nendstream\nendobj\n")
        }
        objects.add("$fontId 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n")
        val out = StringBuilder("%PDF-1.4\n")
        val offsets = mutableListOf(0)
        for (obj in objects) {
            offsets.add(out.length)
            out.append(obj)
        }
        val xref = out.length
        out.append("xref\n0 ${offsets.size}\n")
        out.append("0000000000 65535 f \n")
        for (i in 1 until offsets.size) {
            out.append(offsets[i].toString().padStart(10, '0')).append(" 00000 n \n")
        }
        out.append("trailer\n<< /Size ${offsets.size} /Root 1 0 R >>\nstartxref\n$xref\n%%EOF\n")
        return out.toString().toByteArray(Charsets.US_ASCII)
    }

    internal val project = ProjectRef(PROJECT, "SampleApp", "examples/sample")
    internal val options = TaskOptions(
        true, "ask", listOf(WorkspaceOption(PROJECT, "SampleApp", "Mobile workspace", true, 0)),
        listOf(
            AgentOption("codex", "Codex", true, "Terminal", true,
                models = listOf(ModelOption("default", "Default", efforts = listOf("medium", "high"))), markPreset = true),
            AgentOption("claude", "Claude Code", true, "Terminal", true,
                models = listOf(ModelOption("sonnet", "Sonnet", efforts = listOf("medium", "high"))), markPreset = true),
            AgentOption("cursor", "Cursor", true, "Editor", true,
                models = listOf(ModelOption("auto", "Auto")), markPreset = true),
            AgentOption("antigravity", "Antigravity", true, "Editor", true,
                models = listOf(ModelOption("default", "Default")), markPreset = true),
        ),
        attachmentsSupported = true,
    )
    private val report = """
        ## Cold launch results

        Deferring the index cut first display time by **32%**. The [raw trace](trace.csv) includes both runs, validated with [Old cache check](askhuman://agent/claude:build) alongside [Repeat the launch benchmark on a tablet](askhuman://todo/t1).

        Related sessions: [Reduce startup time](askhuman://agent/codex:review), [Benchmark cold launch](askhuman://agent/grok:bench), [Ship startup patches](askhuman://agent/antigravity:ship), archived [Old benchmark](askhuman://agent/codex:deadbeef), and [Ambiguous draft](askhuman://agent/cursor:dup9).

        | Metric | Before | After |
        | --- | ---: | ---: |
        | First display | 710 ms | 480 ms |
        | Ready for input | 820 ms | 610 ms |

        ```mermaid
        flowchart LR
          Launch --> Render --> Index
        ```

        ```html preview
        <article><h3>SampleApp</h3><progress value="68" max="100"></progress><p>Ready in 480 ms</p></article>
        ```
    """.trimIndent()

    internal fun agent(key: String, name: String, status: String, now: Long): AgentView {
        val kind = key.substringBefore(':')
        val kindLabel = when (kind) {
            "codex" -> "Codex"
            "claude" -> "Claude"
            "cursor" -> "Cursor"
            "antigravity" -> "Antigravity"
            "grok" -> "Grok"
            "dsh" -> "DeepSeek"
            "pi" -> "Pi"
            else -> "Terminal"
        }
        return AgentView(
            key, kind, kindLabel,
            key.substringAfter(':'), name, project, status, now - 900_000, now - 12_000, 436u, 19u,
            CanInterject(status != "waiting" && status != "ended", reason = if (status == "ended") "ended" else null), key == BUILD,
            currentTool = if (status == "working") "Running unit tests" else null,
            waitingRequestId = if (key == REVIEW) "review" else null,
            waitingPreview = if (key == REVIEW) "Choose the rollout strategy" else null,
        )
    }

    fun demo(nowMs: Long = System.currentTimeMillis()): EngineState {
        val review = agent(REVIEW, "Reduce startup time", "waiting", nowMs)
        val build = agent(BUILD, "Verify offline cache", "working", nowMs)
        val preview = agent(PREVIEW, "Preview refresh", "idle", nowMs)
        val bench = agent(BENCH, "Benchmark cold launch", "idle", nowMs)
        val ship = agent(SHIP, "Ship startup patches", "ended", nowMs)
        val attachments = listOf(
            file("shot-launch", "cold-launch.png", "image/png", preview = true),
            file("shot-flame", "flamegraph.png", "image/png"),
            file("shot-memory", "memory-trace.png", "image/png"),
            file("report", "results.md", "text/markdown"),
            file("summary-pdf", "summary.pdf", "application/pdf"),
            file("chart", "chart.svg", "image/svg+xml"),
        )
        val ask = AskView(true, MessageView(report, attachments), listOf(
            QuestionView("Which rollout should I prepare?", listOf(OptionView("Canary", true), OptionView("All users", false))),
            QuestionView("Where should I run the benchmark?", listOf(OptionView("Phone", true), OptionView("Tablet", false))),
        ), false, false, quickReplies = listOf("Use the recommendations", "Show the traces"), annotatable = true)
        val permission = ConfirmView(
            "Allow the integration tests to run?",
            listOf(ConfirmFieldView("command", "Command", "./scripts/check-integration.sh", "code")),
            ConfirmDetailView("Run the local integration suite", "The suite starts a **local** test server."),
            listOf(ConfirmChoiceView(0, "Allow once", "Run this command", "allow", true),
                ConfirmChoiceView(1, "Deny", "Keep the current results", "deny", false)),
            "Confirm", nowMs + 900_000, defaultIndex = 0, dismissIndex = 1,
        )
        fun note(text: String, awayReport: Boolean = false) = AskView(
            true, MessageView(text, emptyList()),
            listOf(QuestionView("Read", listOf(OptionView("Read", true)))), false, true,
            isNote = true, awayReport = awayReport,
        )
        fun item(mac: String, id: String, agent: AgentView, age: Long, ask: AskView? = null, confirm: ConfirmView? = null): InboxItem {
            val kind = if (confirm != null) "confirm" else "ask"
            val ref = AgentRef(agent.kind, agent.kindLabel)
            val text = ask?.message?.text ?: confirm!!.title
            val hash = sha256Hex(text.encodeToByteArray())
            val view = RequestView(
                id, kind, nowMs - age, ref, project, "cli", hash, sessionTitle = agent.title, agentKey = agent.key,
                sessionInfo = RequestSessionInfo(model = "Default", workspace = "SampleApp"), ask = ask, confirm = confirm,
                inlineAssets = if (id == "review") listOf(InlineAssetRef(listOf(traceKey), InlineAssetStatus.FILE, trace)) else emptyList(),
                refs = when (id) {
                    "review" -> listOf(
                        RefView(
                            kind = "agent",
                            id = BUILD,
                            state = "working",
                            resolvedId = BUILD,
                            agentKind = "claude",
                            title = "Old snapshot title",
                        ),
                        RefView(
                            kind = "todo",
                            id = "t1",
                            state = "claimed",
                            project = PROJECT,
                        ),
                        RefView(
                            kind = "agent",
                            id = REVIEW,
                            state = "waiting",
                            resolvedId = REVIEW,
                            agentKind = "codex",
                            title = review.title,
                        ),
                        RefView(
                            kind = "agent",
                            id = BENCH,
                            state = "idle",
                            resolvedId = BENCH,
                            agentKind = "grok",
                            title = bench.title,
                        ),
                        RefView(
                            kind = "agent",
                            id = SHIP,
                            state = "ended",
                            resolvedId = SHIP,
                            agentKind = "antigravity",
                            title = ship.title,
                        ),
                        RefView(
                            kind = "agent",
                            id = "codex:deadbeef",
                            state = "gone",
                            agentKind = "codex",
                            title = "Old benchmark",
                        ),
                        RefView(
                            kind = "agent",
                            id = "cursor:dup9",
                            state = "gone",
                            agentKind = "cursor",
                            ambiguous = true,
                        ),
                    )
                    "baseline" -> listOf(
                        RefView(
                            kind = "agent",
                            id = BUILD,
                            state = "working",
                            resolvedId = BUILD,
                            agentKind = "claude",
                            title = build.title,
                        ),
                        RefView(
                            kind = "agent",
                            id = "codex:deadbeef",
                            state = "gone",
                            agentKind = "codex",
                            title = "Old benchmark",
                        ),
                    )
                    else -> emptyList()
                },
                popupKind = if (confirm != null) "permission" else null,
            )
            return InboxItem(mac, RequestSummary(id, kind, project, ref, view.createdAt, PreviewLine.make(text),
                hash, text.length.toULong(), agent.title, popupKind = view.popupKind), view)
        }
        val inbox = listOf(
            item(STUDIO, "review", review, 30_000, ask),
            item(LAPTOP, "permission", preview, 95_000, confirm = permission),
            item(STUDIO, "note-a", build, 135_000, note(
                "**Cache migration** finished. All 24 test fixtures opened.\n\n" +
                    "| Suite | Result |\n| --- | --- |\n| Cache fixtures | 24/24 passed |\n| Migration | 18 ms |",
            )),
            item(STUDIO, "note-b", build, 190_000, note(
                "Finished the overnight offline smoke test while you were away. Logs are ready with no regressions.",
                awayReport = true,
            )),
            item(LAPTOP, "layout", preview, 240_000, AskView(true, MessageView("Check the **compact layout** before merging.", emptyList()),
                listOf(QuestionView("Keep the sidebar?", listOf(OptionView("Hide on phones", true), OptionView("Keep", false)))), true, true)),
        )
        val mark = MarkEntry(REVIEW, "i:rocket", "indigo", nowMs.toULong(), "Launch")
        fun mac(id: String, name: String, icon: String) = MacRuntimeState(
            id, name, icon = icon, online = true, epoch = "demo", caps = caps, slot = SlotInfo(true, true),
            away = AwayState(1u, muteAll = false), pendingCount = inbox.count { it.macId == id }, lastSeenAtMs = nowMs,
            marks = if (id == STUDIO) mapOf(REVIEW to mark) else emptyMap(), marksRev = 1u, fullSynced = true,
        )
        val todo = TodoItem("t1", "Repeat the launch benchmark on a tablet", (nowMs - 55_000).toULong(), claimedBy = "Codex")
        val list = ProjectTodos(PROJECT, true, 1u, project.name, true,
            listOf(todo, TodoItem("t2", "Publish release notes", nowMs.toULong())), 2u,
            listOf(TodoDoneItem("t0", "Capture baseline", (nowMs - 900_000).toULong(), (nowMs - 600_000).toULong())), 1u)
        fun todos(id: String) = TodoState(id, TodoProjects(1u, "icloud",
            listOf(TodoProjectRow(PROJECT, project.name, 2u, 1u, "shared", "synced")),
            TodoSyncInfo(true, "ready", 0u, nowMs.toULong(), nowMs.toULong(), emptyList())),
            mapOf(PROJECT to list), mapOf("t1" to TodoDetail("t1", true, 1u, "claimed", todo.text, todo.createdAtMs,
                emptyList(), 0u, TodoDetailProject(PROJECT, project.name), claimedBy = "Codex")))
        val old = item(
            STUDIO,
            "baseline",
            review,
            3_600_000,
            ask.copy(message = MessageView(
                "Record a baseline with [Verify offline cache](askhuman://agent/claude:build) (superseding [Old benchmark](askhuman://agent/codex:deadbeef))?",
                listOf(
                    file("shot-launch", "cold-launch.png", "image/png", preview = true),
                    file("shot-flame", "flamegraph.png", "image/png"),
                ),
            )),
        )
        val titles = listOf(SessionTitleChange(nowMs - 7_200_000, "Benchmark launch", "agent"),
            SessionTitleChange(nowMs - 1_800_000, review.title, "user"))
        return EngineState(
            connection = ConnectionState.Connected(MqttTransportVia.PLAINTEXT_LOOPBACK), foreground = true,
            deliveryMode = DeliveryMode.HYBRID,
            macs = mapOf(STUDIO to mac(STUDIO, "Design Studio", "mac-studio"), LAPTOP to mac(LAPTOP, "Travel Mac", "macbook")),
            inbox = inbox, agents = mapOf(STUDIO to listOf(review, build, bench, ship).associateBy { it.key }, LAPTOP to mapOf(PREVIEW to preview)),
            follows = mapOf(STUDIO to setOf(BUILD)), taskOptions = mapOf(STUDIO to options, LAPTOP to options),
            todos = mapOf(TodoSource.ICloud to todos(STUDIO), TodoSource.Mac(STUDIO) to todos(STUDIO), TodoSource.Mac(LAPTOP) to todos(LAPTOP)),
            history = listOf(HistoryEntry(STUDIO, "Design Studio", old.view!!, HistoryOutcome.ANSWERED, nowMs - 3_500_000,
                answers = listOf(AnswerItem(0, text = "Yes, use the same device.")))),
            titleTimelines = listOf(SavedTitleTimeline(STUDIO, REVIEW, titles, nowMs)),
        )
    }

    fun offline(nowMs: Long = System.currentTimeMillis()) = demo(nowMs).let { state ->
        state.copy(connection = ConnectionState.Disconnected, macs = state.macs.mapValues { it.value.copy(online = false, fullSynced = false) },
            todos = state.todos.mapValues { it.value.copy(proxyMacId = null) })
    }

    fun error(reason: String = "Broker unavailable") = offline().copy(connection = ConnectionState.Error(reason))
}
