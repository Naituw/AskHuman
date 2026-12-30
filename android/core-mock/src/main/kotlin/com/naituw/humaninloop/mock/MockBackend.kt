package com.naituw.humaninloop.mock

import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.*
import com.naituw.humaninloop.transport.MqttTransportVia
import kotlinx.coroutines.flow.*
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

class MockBackend(
    initial: EngineState = MockScenarios.demo(),
    private val nowMs: () -> Long = System::currentTimeMillis,
) : BackendOperations() {
    private val changes = MutableStateFlow(initial)
    private val signals = MutableSharedFlow<EngineEvent>(extraBufferCapacity = 64)
    override val state = changes.asStateFlow()
    override val events = signals.asSharedFlow()
    private var data: EngineState
        get() = changes.value
        set(value) { changes.value = value }
    private val store = InMemoryLocalStore(nowMs = nowMs)
    private val uploads = mutableMapOf<String, ByteArray>()

    init {
        store.appendHistory(initial.history)
        for (timeline in initial.titleTimelines) store.saveTitleTimeline(timeline.macId, timeline.agentKey, timeline.changes)
    }

    private fun mac(id: String, change: (MacRuntimeState) -> MacRuntimeState) {
        data = data.copy(macs = data.macs + (id to change(data.macs.getValue(id))))
    }

    private fun items(inbox: List<InboxItem>) {
        data = data.copy(inbox = inbox, macs = data.macs.mapValues { (id, mac) ->
            mac.copy(pendingCount = inbox.count { it.macId == id && !it.locallyDismissedWhileOffline })
        })
    }

    fun setMacOnline(macId: String, online: Boolean) {
        mac(macId) { it.copy(online = online, fullSynced = online) }
        if (online) items(data.inbox.map {
            if (it.macId == macId && it.locallyDismissedWhileOffline) it.copy(locallyDismissedWhileOffline = false, unread = true) else it
        })
        data = data.copy(watches = data.watches.mapValues { (key, value) ->
            if (key.macId == macId) value.copy(active = online && data.foreground) else value
        })
        route()
    }

    fun simulateError(reason: String = "Network unavailable", permanent: Boolean = false) {
        data.macs.keys.forEach { setMacOnline(it, false) }
        data = data.copy(connection = ConnectionState.Error(reason, permanent))
        signals.tryEmit(EngineEvent.Error(reason))
    }

    override suspend fun start() = Unit
    override suspend fun setForeground(foreground: Boolean) {
        data = data.copy(foreground = foreground, watches = data.watches.mapValues { (key, value) ->
            value.copy(active = foreground && data.macs[key.macId]?.online == true)
        })
        if (!foreground && data.deliveryMode in setOf(DeliveryMode.FCM, DeliveryMode.UNIFIED_PUSH, DeliveryMode.FOREGROUND_ONLY)) shutdown()
        else if (foreground && data.connection == ConnectionState.Disconnected) reconnect()
    }

    override suspend fun reconnect() {
        data = data.copy(connection = ConnectionState.Connected(MqttTransportVia.PLAINTEXT_LOOPBACK))
        data.macs.keys.forEach { setMacOnline(it, true) }
        for (item in data.outbox) retrySubmission(item.clientMsgId)
    }

    override suspend fun setDeliveryMode(mode: DeliveryMode) { data = data.copy(deliveryMode = mode) }
    override suspend fun shutdown() {
        data.macs.keys.forEach { setMacOnline(it, false) }
        data = data.copy(connection = ConnectionState.Disconnected)
    }

    override suspend fun startPairing(pairCodeRaw: String) {
        val session = if (pairCodeRaw.isBlank()) PairingSession(PairingStage.FAILED, reason = "Invalid code")
        else PairingSession(PairingStage.SAS, randomDeviceId(), "Demo device", "042817")
        data = data.copy(pairing = session)
    }

    fun acceptPairing() {
        val pairing = checkNotNull(data.pairing)
        val id = checkNotNull(pairing.macId)
        val mac = MacRuntimeState(id, pairing.macName!!, online = true, caps = MockScenarios.caps, fullSynced = true)
        data = data.copy(pairing = pairing.copy(stage = PairingStage.DONE), macs = data.macs + (id to mac))
        signals.tryEmit(EngineEvent.PairingFinished(id))
    }

    override suspend fun cancelPairing() { data = data.copy(pairing = null) }
    override suspend fun unpairMac(macId: String) {
        removeMac(macId)
        signals.emit(EngineEvent.MacUnpaired(macId))
    }

    private suspend fun removeMac(macId: String) {
        store.forget(macId)
        if (data.activeRequest?.macId == macId) closeRequest()
        data = data.copy(
            macs = data.macs - macId, agents = data.agents - macId, follows = data.follows - macId,
            watches = data.watches.filterKeys { it.macId != macId }, interjects = data.interjects.filterKeys { it.macId != macId },
            todos = data.todos - TodoSource.Mac(macId), history = store.history(), titleTimelines = store.titleTimelines(),
            historyExchanges = data.historyExchanges.filterKeys { it.macId != macId },
            taskOptions = data.taskOptions - macId, taskSkills = data.taskSkills - macId, taskTodos = data.taskTodos - macId,
            uploads = data.uploads.filterValues { it.macId != macId }, outbox = data.outbox.filterNot { it.macId == macId },
        )
        items(data.inbox.filterNot { it.macId == macId })
        route()
    }

    override suspend fun forgetAll() {
        data.macs.keys.forEach { removeMac(it) }
        uploads.clear()
        data = EngineState()
        signals.emit(EngineEvent.MacUnpaired(null))
    }
    override suspend fun setMacAlias(macId: String, alias: String?) = mac(macId) { it.copy(aliasName = alias?.trim()?.ifBlank { null }) }
    override suspend fun setMacIcon(macId: String, icon: String?) = mac(macId) { it.copy(icon = DeviceIcon.normalize(icon)?.id) }

    override suspend fun openRequest(macId: String, requestId: String) {
        val key = RequestKey(macId, requestId)
        if (data.activeRequest != key) closeRequest()
        data = data.copy(activeRequest = key)
        markSeen(macId, requestId)
    }
    override suspend fun closeRequest() { data = data.copy(activeRequest = null, sessionHistory = emptyMap()) }
    override suspend fun markSeen(macId: String, requestId: String) {
        items(data.inbox.map { if (it.key == RequestKey(macId, requestId)) it.copy(unread = false) else it })
    }
    override suspend fun dismissOfflineRequest(macId: String, requestId: String) {
        if (data.macs[macId]?.online == true) return
        items(data.inbox.map { if (it.key == RequestKey(macId, requestId)) it.copy(locallyDismissedWhileOffline = true) else it })
        if (data.activeRequest == RequestKey(macId, requestId)) closeRequest()
    }
    override suspend fun saveDraft(macId: String, requestId: String, draft: Draft) {
        store.saveDraft(macId, requestId, draft)
        items(data.inbox.map { if (it.key == RequestKey(macId, requestId)) it.copy(hasDraft = !draft.isEmpty) else it })
    }
    override suspend fun loadDraft(macId: String, requestId: String) = store.draft(macId, requestId)

    private suspend fun finish(id: String, rid: String, message: WireMessage) {
        val request = data.request(id, rid) ?: return
        val answer = message as? AnswerSubmit
        val confirm = message as? ConfirmDecide
        val cancelled = answer?.action == "cancel" || confirm?.dismiss == true
        val view = checkNotNull(request.view)
        val entry = HistoryEntry(
            id, data.macs.getValue(id).displayName, view,
            if (cancelled) HistoryOutcome.CANCELLED else HistoryOutcome.ANSWERED, nowMs(),
            answers = if (message is NoteAckBatch) listOf(AnswerItem(0, listOf(0))) else answer?.answers.orEmpty(),
            annotations = answer?.annotations.orEmpty(),
            attachmentAnnotations = answer?.attachmentAnnotations.orEmpty(), confirmInput = confirm?.input,
            confirmChoice = view.confirm?.choices?.find { it.wireIndex == confirm?.wireIndex }?.label,
        )
        store.appendHistory(entry)
        store.removeDraft(id, rid)
        store.markResolved(id, rid)
        items(data.inbox - request)
        if (data.activeRequest == request.key) closeRequest()
        data = data.copy(history = store.history())
        signals.emit(EngineEvent.RequestFinished(entry))
    }

    override suspend fun retrySubmission(clientMsgId: String) {
        val item = data.outbox.first { it.clientMsgId == clientMsgId }
        discardSubmission(clientMsgId)
        submit(item.macId, item.message())
    }
    override suspend fun discardSubmission(clientMsgId: String) {
        data = data.copy(outbox = data.outbox.filterNot { it.clientMsgId == clientMsgId })
    }

    override suspend fun submit(macId: String, message: WireMessage) {
        if (data.macs[macId]?.online != true && message !is WatchClose) {
            val item = OutboxItem(macId, message, nowMs())
            data = data.copy(outbox = data.outbox + item)
            return
        }
        val agents = data.agents[macId].orEmpty()
        when (message) {
            is AnswerSubmit -> finish(macId, message.requestId, message)
            is ConfirmDecide -> finish(macId, message.requestId, message)
            is NoteAckBatch -> message.requestIds.forEach { finish(macId, it, message) }
            is WatchOpen -> {
                val key = AgentKey(macId, message.agentKey)
                check(key in data.watches || data.watches.size < MAX_LIVE_WATCH_PER_PHONE)
                val agent = agents[message.agentKey]
                val frame = WatchFrame(message.agentKey, 1u, buildJsonObject {
                    put("title", agent?.title)
                    put("text", agent?.currentTool ?: agent?.waitingPreview ?: "Ready for the next task")
                })
                data = data.copy(watches = data.watches + (key to WatchState(data.foreground, frame)))
            }
            is WatchClose -> data = data.copy(watches = data.watches - AgentKey(macId, message.agentKey))
            is FollowSet -> {
                val old = data.follows[macId].orEmpty()
                val keys = if (message.on) old + message.agentKey else old - message.agentKey
                check(keys.size <= MAX_FOLLOW)
                data = data.copy(follows = data.follows + (macId to keys))
            }
            is InterjectSend -> {
                val key = AgentKey(macId, message.agentKey)
                val revision = (data.interjects[key]?.revision ?: 0uL) + 1u
                val pending = InterjectState(message.agentKey, 1u, message.text, 1u, revision, clientMsgId = message.clientMsgId)
                data = data.copy(interjects = data.interjects + (key to pending))
                signals.emit(EngineEvent.InterjectResult(macId, InterjectAck(message.clientMsgId, message.agentKey, "queued", 1u)))
            }
            is InterjectClear -> {
                val key = AgentKey(macId, message.agentKey)
                val cleared = InterjectState(message.agentKey, 0u, clientMsgId = message.clientMsgId)
                data = data.copy(interjects = data.interjects + (key to cleared))
            }
            is InterjectQuery -> {
                val key = AgentKey(macId, message.agentKey)
                val value = data.interjects[key] ?: InterjectState(message.agentKey, 0u)
                val result = if (message.take == true) value.copy(pending = 0u, recalled = value.pending) else value
                data = data.copy(interjects = data.interjects + (key to result))
            }
            is SlotTake -> mac(macId) { it.copy(slot = SlotInfo(true, true)) }
            is AwaySet -> mac(macId) {
                val old = it.away ?: AwayState(0u)
                if (old.muteAll == true && message.muteAll == null) return@mac it
                it.copy(away = old.copy(
                    rev = old.rev + 1u, global = if (message.on) AwayGlobal(nowMs(), message.note) else null,
                    muteAll = message.muteAll ?: old.muteAll,
                    pausedSinceMs = if (message.muteAll == true) nowMs() else null,
                    sessions = if (message.on) old.sessions else old.sessions.filterNot { s -> s.mode == "normal" },
                ))
            }
            is AwaySessionSet -> mac(macId) {
                val old = it.away ?: AwayState(0u)
                val sessions = old.sessions.filterNot { session -> session.sessionId == message.sessionId }
                val update = AwaySession(message.sessionId, message.setting, nowMs(), message.note)
                it.copy(away = old.copy(rev = old.rev + 1u, sessions = if (message.setting == "follow") sessions else sessions + update))
            }
            is TaskOptionsGet -> data = data.copy(taskOptions = data.taskOptions + (macId to MockScenarios.options.copy(reqId = message.reqId)))
            is TaskSkillsGet -> {
                val skills = TaskSkills(message.reqId, message.workspaceId, message.agentKind, "ok", SkillDeliveryMode.NATIVE_MULTI,
                    listOf(SkillOption("review", SkillScope.PROJECT, "Review changes"), SkillOption("test", SkillScope.USER)))
                data = data.copy(taskSkills = data.taskSkills + (macId to skills))
            }
            is TaskTodosGet -> {
                val todos = data.todos[TodoSource.Mac(macId)]?.lists?.get(message.workspaceId)?.pending.orEmpty()
                val options = TaskTodos(message.workspaceId, todos.map { TodoOption(it.id, it.text, it.auto, it.att) }, 0u)
                data = data.copy(taskTodos = data.taskTodos + (macId to options))
            }
            is TaskCreate -> {
                val id = message.clientMsgId
                if (id in data.tasks) return
                val key = "${message.agentKind}:$id"
                val new = MockScenarios.agent(key, message.text.take(60), "working", nowMs())
                data = data.copy(agents = data.agents + (macId to (agents + (key to new))),
                    tasks = data.tasks + (id to TaskStatus(id, "launched", agentKey = key)))
                message.mark?.let { editSessionMark(macId, key, it) }
            }
            is SessionEdit -> edit(macId, message)
            else -> error("Unexpected demo message")
        }
    }

    private suspend fun edit(id: String, message: SessionEdit) {
        val key = message.agentKey
        val title = message.title
        if (message.op == SessionEditOp.SET_MARK) mac(id) {
            val mark = message.mark?.let { value -> MarkEntry(key, value.glyph, value.color, nowMs().toULong(), value.label) }
            it.copy(marks = if (mark == null) it.marks - key else it.marks + (key to mark), marksRev = (it.marksRev ?: 0uL) + 1u)
        } else if (title != null) {
            val agents = data.agents.getValue(id)
            val old = agents.getValue(key)
            val changes = data.titleTimelines.find { it.macId == id && it.agentKey == key }?.changes
                ?: listOf(SessionTitleChange(old.startedAt, old.title, "agent"))
            store.saveTitleTimeline(id, key, changes + SessionTitleChange(nowMs(), title, "user"))
            data = data.copy(agents = data.agents + (id to (agents + (key to old.copy(title = title)))), titleTimelines = store.titleTimelines())
        }
        signals.emit(EngineEvent.SessionEdited(id, SessionEditResult(message.clientMsgId, key, message.op, true,
            mark = message.mark, title = title?.let { SessionTitleView(it, emptyList()) })))
    }

    override suspend fun fetchAsset(macId: String, assetId: String, variant: String?) =
        (MockScenarios.files[assetId] ?: uploads[assetId])?.copyOf() ?: throw java.io.IOException("notFound")
    override suspend fun fetchAttachmentLink(macId: String, assetId: String, refKey: String, image: Boolean) = when {
        assetId == "report" && refKey == MockScenarios.traceKey && !image -> MockScenarios.trace
        assetId == "report" && refKey == MockScenarios.launchKey && image -> MockScenarios.launchImage
        else -> null
    }

    override suspend fun stageUpload(macId: String, fileName: String, mime: String, bytes: ByteArray, scope: UploadScope?): String {
        require(bytes.size <= MAX_ASSET_BYTES)
        val id = randomDeviceId()
        val count = maxOf(1, (bytes.size + ASSET_CHUNK_BYTES - 1) / ASSET_CHUNK_BYTES).toULong()
        val begin = UploadBegin(id, fileName, mime, bytes.size.toULong(), count, sha256Hex(bytes),
            scope ?: UploadScope(requestId = data.activeRequest?.requestId))
        uploads[id] = bytes.copyOf()
        data = data.copy(uploads = data.uploads + (id to UploadState(macId, begin, count, "complete")))
        return id
    }
    override suspend fun cancelUpload(macId: String, uploadId: String) {
        uploads.remove(uploadId)
        data = data.copy(uploads = data.uploads - uploadId)
    }

    override suspend fun registerPushHandle(
        provider: String, handle: String, env: String, expiresAtSec: Long, tokenDigest: String, relayUrl: String,
        force: Boolean, targetMacId: String?, p256dh: String?, auth: String?,
    ) {
        for (id in data.macs.keys.filter { targetMacId == null || it == targetMacId }) mac(id) {
            it.copy(pushState = PushState("ok", provider, false, (it.pushState?.regGeneration ?: 0uL) + 1u))
        }
    }
    override suspend fun unregisterPush(macId: String?) {
        for (id in data.macs.keys.filter { macId == null || it == macId }) mac(id) { it.copy(pushState = null, probeStatus = null) }
    }
    override suspend fun startFcmProbe(macId: String, delaySecs: Int): String {
        mac(macId) { it.copy(probeStatus = "accepted") }
        return randomMsgId()
    }
    override suspend fun flushPendingProbeAcks() {
        for (id in data.macs.values.filter { it.probeStatus == "accepted" }.map { it.macId }) {
            mac(id) { it.copy(probeStatus = "verified", pushState = it.pushState?.copy(verified = true)) }
        }
    }
    override suspend fun onIncomingPushDeliver(macId: String, deliver: PushDeliver) {
        val plain = deliver.payload
        if (store.recordPush(macId, plain, deliver.collapseId, nowMs()) != PushDisposition.ACCEPTED) return
        val id = plain.rid ?: return
        if (plain.k == "resolved") signals.emit(EngineEvent.NotificationCancelled(macId, id))
        else signals.emit(EngineEvent.NotificationReceived(macId, deliver))
    }

    override suspend fun selectTodoSource(source: TodoSource) {
        data = data.copy(todoSource = source)
        route()
    }
    override suspend fun refreshTodos() = route()
    private fun route() {
        val sources = data.todos.toMutableMap()
        for (id in data.macs.keys) {
            val key = TodoSource.Mac(id)
            sources[key] = (sources[key] ?: TodoState()).copy(proxyMacId = id.takeIf { data.macs[id]?.online == true })
        }
        val cloud = sources.values.find { it.proxyMacId != null && it.projects?.mode == "icloud" && data.macs[it.proxyMacId]?.online == true }
        sources[TodoSource.ICloud] = cloud ?: TodoState()
        data = data.copy(todos = sources)
    }

    override suspend fun todo(message: WireMessage) {
        val state = data.selectedTodos
        val mac = checkNotNull(state.proxyMacId)
        if (message is TodoListGet) return
        val next = when (message) {
            is TodoOperation -> applyTodo(state, message, nowMs().toULong())
            is TodoGet -> state.withDetail(message.todoId)
            else -> error("Unexpected todo message")
        }
        val cloud = state.projects?.mode == "icloud"
        data = data.copy(todos = data.todos.mapValues { (source, value) ->
            if (source == data.todoSource || (cloud && value.projects?.mode == "icloud")) next.copy(proxyMacId = value.proxyMacId)
            else value
        })
        if (message is TodoOperation) signals.emit(EngineEvent.TodoResult(mac, next.lastAck!!))
    }

    override suspend fun fetchSessionHistory(macId: String, agentKey: String, beforeId: String?) {
        val key = AgentKey(macId, agentKey)
        val all = data.history.filter {
            it.macId == macId && it.request.agentKey == agentKey && it.outcome == HistoryOutcome.ANSWERED
        }
        val offset = all.indexOfFirst { it.request.id == beforeId } + 1
        val rows = all.drop(offset).take(SESSION_HISTORY_PAGE).map { entry ->
            val ask = entry.request.ask
            val isNote = ask?.isNote == true
            val firstAnswer = entry.answers.firstOrNull()
            val replyAttachments = entry.answers.sumOf { it.images.size + it.files.size }.toULong()
            val replyNotes = (entry.annotations.size + entry.attachmentAnnotations.sumOf { group ->
                when (group) {
                    is AttachmentAnnotationGroup.Text -> group.entries.size
                    is AttachmentAnnotationGroup.Image -> group.marks.size
                    is AttachmentAnnotationGroup.Html -> group.entries.size
                }
            }).toULong()
            val hasNoteReply = isNote && (!firstAnswer?.text.isNullOrBlank() || replyAttachments > 0uL || replyNotes > 0uL)
            SessionExchange(
                id = entry.request.id,
                at = entry.finishedAtMs,
                channel = "phone",
                message = ask?.message?.text.orEmpty(),
                qs = if (isNote) {
                    listOf(SessionQuestion("Read", selected = listOf("Received")))
                } else {
                    entry.answers.map { SessionQuestion("Answer", input = it.text) }
                },
                markdown = true,
                isNote = isNote,
                awayReport = ask?.awayReport == true,
                noteReply = if (hasNoteReply) {
                    SessionNoteReply(
                        text = firstAnswer?.text.orEmpty(),
                        delivery = if (ask?.replyMode == "wake") "wake" else "interject",
                        attachments = replyAttachments,
                        notes = replyNotes,
                    )
                } else {
                    null
                },
                inlineAssets = entry.request.inlineAssets,
                refs = entry.request.refs,
            )
        }
        val titles = data.titleTimelines.find { it.macId == macId && it.agentKey == agentKey }?.changes.orEmpty()
        val page = SessionHistory(randomMsgId(), agentKey, rows, offset + rows.size < all.size, titles)
        val previous = if (beforeId == null) emptyList() else data.sessionHistory[key].orEmpty()
        data = data.copy(sessionHistory = data.sessionHistory + (key to (previous + page)))
    }
    override suspend fun fetchHistoryExchange(macId: String, requestId: String): SessionExchange? {
        check(data.macs[macId]?.online == true) { "Device offline" }
        val entry = data.history.find { it.macId == macId && it.request.id == requestId } ?: return null
        val ask = entry.request.ask
        val pictures = ask?.message?.files.orEmpty()
            .filter { it.isImage && it.mime != "image/svg+xml" }
            .mapIndexed { index, asset ->
                val histId = "hist:$requestId:$index"
                if (histId in MockScenarios.files) asset.copy(assetId = histId) else asset
            }
        val exchange = SessionExchange(
            id = entry.request.id,
            at = entry.finishedAtMs,
            channel = "phone",
            message = ask?.message?.text.orEmpty(),
            qs = entry.answers.map { SessionQuestion("Answer", input = it.text) },
            markdown = ask?.isMarkdown != false,
            pictures = pictures,
            inlineAssets = entry.request.inlineAssets,
            refs = entry.request.refs,
        )
        data = data.copy(historyExchanges = data.historyExchanges + (RequestKey(macId, requestId) to exchange))
        return exchange
    }
    override suspend fun fetchSessionTitleHistory(macId: String, agentKey: String) {
        data = data.copy(titleTimelines = store.titleTimelines())
    }
    override suspend fun deleteLocalHistory(id: String) {
        val removed = data.history.find { it.id == id }
        store.removeHistory(id)
        data = data.copy(
            history = store.history(),
            historyExchanges = if (removed != null) {
                data.historyExchanges - RequestKey(removed.macId, removed.request.id)
            } else data.historyExchanges,
        )
    }
    override suspend fun clearLocalHistory() {
        store.clearHistory()
        data = data.copy(
            history = emptyList(),
            titleTimelines = emptyList(),
            sessionHistory = emptyMap(),
            historyExchanges = emptyMap(),
        )
    }
}

private fun TodoState.withDetail(id: String): TodoState {
    val list = lists.values.find { it.pending.any { item -> item.id == id } || it.history.any { item -> item.id == id } } ?: return this
    val item = list.pending.find { it.id == id }
    val done = list.history.find { it.id == id }
    val thread = details[id]?.thread.orEmpty()
    val state = when {
        done != null -> "done"
        item?.claimedBy != null -> "claimed"
        else -> "pending"
    }
    val detail = TodoDetail(id, true, list.rev, state, item?.text ?: done!!.text,
        item?.createdAtMs ?: done!!.createdAtMs, thread, thread.size.toULong(), TodoDetailProject(list.id, list.name),
        claimedBy = item?.claimedBy, reminderOnly = item?.reminderOnly == true, doneAtMs = done?.doneAtMs ?: 0uL)
    return copy(details = details + (id to detail))
}

private fun applyTodo(state: TodoState, op: TodoOperation, now: ULong): TodoState {
    val list = state.lists.getValue(op.id)
    var pending = list.pending
    var history = list.history
    var details = state.details
    val id = op.todoId ?: randomMsgId()
    when (op.op) {
        "add" -> pending = pending + TodoItem(id, op.text!!, now, auto = op.auto == true)
        "edit" -> pending = pending.map { if (it.id == id) it.copy(text = op.text!!, auto = op.auto ?: it.auto) else it }
        "complete" -> {
            val item = pending.first { it.id == id }
            pending = pending - item
            history = listOf(TodoDoneItem(id, item.text, item.createdAtMs, now)) + history
        }
        "restore" -> {
            val item = history.first { it.id == id }
            history = history - item
            pending = pending + TodoItem(id, item.text, item.createdAtMs)
        }
        "remove" -> {
            pending = pending.filterNot { it.id == id }
            history = history.filterNot { it.id == id }
            details = details - id
        }
        "remind" -> pending = pending.map { if (it.id == id) it.copy(reminderOnly = op.on == true) else it }
        "release" -> pending = pending.map { if (it.id == id) it.copy(claimedBy = null) else it }
        "reorder" -> pending = pending.sortedBy { op.order!!.indexOf(it.id) }
        "note" -> {
            val detail = state.withDetail(id).details.getValue(id)
            val note = TodoThreadEntry(randomMsgId(), now, "note", op.text!!, human = true)
            details = details + (id to detail.copy(thread = detail.thread + note, threadTotal = detail.threadTotal + 1u))
            pending = pending.map { if (it.id == id) it.copy(thread = it.thread + 1u) else it }
        }
    }
    val result = list.copy(rev = list.rev + 1u, pending = pending, history = history,
        pendingTotal = pending.size.toULong(), historyTotal = history.size.toULong())
    val projects = state.projects?.let { catalog ->
        catalog.copy(rev = catalog.rev + 1u, projects = catalog.projects.map {
            if (it.id == list.id) it.copy(pending = result.pendingTotal, history = result.historyTotal) else it
        })
    }
    return state.copy(projects = projects, lists = state.lists + (op.id to result), details = details,
        lastAck = TodoAck(op.clientMsgId, "ok", todoId = id, list = result)).withDetail(id)
}
