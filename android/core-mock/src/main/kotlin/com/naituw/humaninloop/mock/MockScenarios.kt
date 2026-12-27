package com.naituw.humaninloop.mock

import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.markdown.InlineRefKey
import com.naituw.humaninloop.markdown.PreviewLine
import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.*
import com.naituw.humaninloop.transport.MqttTransportVia

/** Ready to render without a coroutine, Android context, network, or clock advance. */
object MockScenarios {
    const val STUDIO = "aaaaaaaaaaaaaaaaaaaaaaaaaa"
    const val LAPTOP = "bbbbbbbbbbbbbbbbbbbbbbbbba"
    const val PROJECT = "sample"
    const val REVIEW = "codex:review"
    const val BUILD = "claude:build"
    const val PREVIEW = "cursor:preview"

    val caps = Caps(
        true, true, true, bgMqttPush = true, pushProbe = true, trafficUsage = true, taskSkills = true,
        todos = true, answerTodos = true, away = true, annotations = true, attachmentAnnotations = true,
        htmlAnnotations = true, notes = true, batchNoteAck = true, sessionHistory = true, historyPictures = true,
        leanAgents = true, binary = true, assetPreview = true, htmlBlocks = true, attachmentLinks = true,
        attachmentImages = true, inlineAssets = true, messageRefs = true, sessionMarks = true,
    )

    internal val files = mapOf(
        "report" to "# Cold launch\n\nFirst display improved by **32%**.\n\nSee [trace](trace.csv) for details.".encodeToByteArray(),
        "trace" to "run,before_ms,after_ms\n1,710,480\n2,682,456\n".encodeToByteArray(),
        "chart" to """<svg xmlns="http://www.w3.org/2000/svg" width="320" height="144">
            <rect width="320" height="144" fill="#f6f8ff"/>
            <path stroke="#4963d8" stroke-width="24" d="M32 41H284"/>
            <path stroke="#16866f" stroke-width="24" d="M32 98H202"/>
        </svg>""".trimIndent().encodeToByteArray(),
    )
    internal val traceKey = InlineRefKey.computeRefKey("trace.csv")
    internal val trace = file("trace", "trace.csv", "text/csv")
    private fun file(id: String, name: String, mime: String): AssetRef {
        val bytes = files.getValue(id)
        return AssetRef(id, name, bytes.size.toULong(), mime, mime.startsWith("image/"),
            projectFileLinks = id == "report", sha256 = sha256Hex(bytes))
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

        Deferring the index cut first display time by **32%**. The [raw trace](trace.csv) includes both runs.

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
            CanInterject(status != "waiting"), key == BUILD,
            currentTool = if (status == "working") "Running unit tests" else null,
            waitingRequestId = if (key == REVIEW) "review" else null,
            waitingPreview = if (key == REVIEW) "Choose the rollout strategy" else null,
        )
    }

    fun demo(nowMs: Long = System.currentTimeMillis()): EngineState {
        val review = agent(REVIEW, "Reduce startup time", "waiting", nowMs)
        val build = agent(BUILD, "Verify offline cache", "working", nowMs)
        val preview = agent(PREVIEW, "Preview refresh", "idle", nowMs)
        val attachments = listOf(file("report", "results.md", "text/markdown"), file("chart", "chart.svg", "image/svg+xml"))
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
        fun note(text: String) = AskView(true, MessageView(text, emptyList()),
            listOf(QuestionView("Read", listOf(OptionView("Read", true)))), false, true, isNote = true)
        fun item(mac: String, id: String, agent: AgentView, age: Long, ask: AskView? = null, confirm: ConfirmView? = null): InboxItem {
            val kind = if (confirm != null) "confirm" else "ask"
            val ref = AgentRef(agent.kind, agent.kindLabel)
            val text = ask?.message?.text ?: confirm!!.title
            val hash = sha256Hex(text.encodeToByteArray())
            val view = RequestView(
                id, kind, nowMs - age, ref, project, "cli", hash, sessionTitle = agent.title, agentKey = agent.key,
                sessionInfo = RequestSessionInfo(model = "Default", workspace = "SampleApp"), ask = ask, confirm = confirm,
                inlineAssets = if (id == "review") listOf(InlineAssetRef(listOf(traceKey), InlineAssetStatus.FILE, trace)) else emptyList(),
                popupKind = if (confirm != null) "permission" else null,
            )
            return InboxItem(mac, RequestSummary(id, kind, project, ref, view.createdAt, PreviewLine.make(text),
                hash, text.length.toULong(), agent.title, popupKind = view.popupKind), view)
        }
        val inbox = listOf(
            item(STUDIO, "review", review, 30_000, ask),
            item(LAPTOP, "permission", preview, 95_000, confirm = permission),
            item(STUDIO, "note-a", build, 135_000, note("**Cache migration** finished. All 24 test fixtures opened.")),
            item(STUDIO, "note-b", build, 190_000, note("The offline smoke test passed. Logs are ready.")),
            item(LAPTOP, "layout", preview, 240_000, AskView(true, MessageView("Check the **compact layout** before merging.", emptyList()),
                listOf(QuestionView("Keep the sidebar?", listOf(OptionView("Hide on phones", true), OptionView("Keep", false)))), true, true)),
        )
        val mark = MarkEntry(REVIEW, "i:rocket", "indigo", nowMs.toULong(), "Launch")
        fun mac(id: String, name: String, icon: String) = MacRuntimeState(
            id, name, icon = icon, online = true, epoch = "demo", caps = caps, slot = SlotInfo(true, true),
            away = AwayState(1u), pendingCount = inbox.count { it.macId == id }, lastSeenAtMs = nowMs,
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
        val old = item(STUDIO, "baseline", review, 3_600_000, ask.copy(message = MessageView("Record a baseline?", emptyList())))
        val titles = listOf(SessionTitleChange(nowMs - 7_200_000, "Benchmark launch", "agent"),
            SessionTitleChange(nowMs - 1_800_000, review.title, "user"))
        return EngineState(
            connection = ConnectionState.Connected(MqttTransportVia.PLAINTEXT_LOOPBACK), foreground = true,
            deliveryMode = DeliveryMode.HYBRID,
            macs = mapOf(STUDIO to mac(STUDIO, "Design Studio", "mac-studio"), LAPTOP to mac(LAPTOP, "Travel Mac", "macbook")),
            inbox = inbox, agents = mapOf(STUDIO to listOf(review, build).associateBy { it.key }, LAPTOP to mapOf(PREVIEW to preview)),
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
