package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.DeliveryMode
import com.naituw.humaninloop.store.Draft
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow

/** A returned operation ID identifies the submission. Its remote outcome arrives in state or events. */
interface RemoteBackend {
    val state: StateFlow<EngineState>
    val events: SharedFlow<EngineEvent>

    suspend fun start()
    suspend fun setForeground(foreground: Boolean)
    suspend fun reconnect()
    /** Drop the active transport without waiting for clean DISCONNECT I/O, then reconnect. */
    suspend fun reconnectUngracefully() = reconnect()
    /** Probe the live connection with a bounded PINGREQ/PINGRESP check; returns false if disconnected. */
    suspend fun probeConnection(timeoutMs: Long = 6_000L, minIdleMs: Long = 0L): Boolean = true
    /** Notify the engine of OS network path switches (Wi-Fi <-> cellular, VPN, reconnect). */
    suspend fun onNetworkPathChanged(satisfied: Boolean, interfaceFingerprint: String) = Unit
    /** Probe and mend a Mac session when foreground alerts arrive out of step with inbox state. */
    suspend fun checkLink(macId: String) = Unit
    /** Open an end-to-end encrypted localhost preview tunnel (Direct LAN first, optional Broker fallback). */
    suspend fun openLocalPreview(macId: String, broker: Boolean = false): LocalPreviewChannel =
        throw LocalPreviewException.Unsupported()
    suspend fun setDeliveryMode(mode: DeliveryMode)
    suspend fun shutdown()

    suspend fun startPairing(pairCodeRaw: String)
    suspend fun cancelPairing()
    suspend fun unpairMac(macId: String)
    suspend fun forgetAll()
    suspend fun setMacAlias(macId: String, alias: String?)
    suspend fun setMacIcon(macId: String, icon: String?)
    suspend fun takeSlot(macId: String)

    suspend fun openRequest(macId: String, requestId: String)
    suspend fun closeRequest()
    suspend fun markSeen(macId: String, requestId: String)
    suspend fun dismissOfflineRequest(macId: String, requestId: String)
    suspend fun saveDraft(macId: String, requestId: String, draft: Draft)
    suspend fun loadDraft(macId: String, requestId: String): Draft?
    suspend fun submitAnswer(
        macId: String, requestId: String, answers: List<AnswerItem>, action: String = "send",
        todoIds: List<String> = emptyList(), directive: AnswerDirective? = null,
        annotations: List<AnnotationItem> = emptyList(),
        attachmentAnnotations: List<AttachmentAnnotationGroup> = emptyList(), wake: Boolean = false,
    ): String
    suspend fun ackNotesBatch(macId: String, requestIds: List<String>): String
    suspend fun submitConfirm(
        macId: String, requestId: String, wireIndex: Int? = null, dismiss: Boolean = false, input: String? = null,
    ): String
    suspend fun cancelRequest(macId: String, requestId: String): String
    suspend fun retrySubmission(clientMsgId: String)
    suspend fun discardSubmission(clientMsgId: String)

    suspend fun fetchAsset(macId: String, assetId: String, variant: String? = null): ByteArray
    suspend fun fetchInlineAssetLink(macId: String, requestId: String, refKey: String): AssetRef?
    suspend fun fetchAttachmentLink(macId: String, assetId: String, refKey: String, image: Boolean = false): AssetRef?
    /** Defaults to the open request. Returns immediately after staging so a transfer can be cancelled. */
    suspend fun stageUpload(
        macId: String, fileName: String, mime: String, bytes: ByteArray, scope: UploadScope? = null,
    ): String
    suspend fun cancelUpload(macId: String, uploadId: String)

    suspend fun registerPushHandle(
        provider: String, handle: String, env: String, expiresAtSec: Long, tokenDigest: String, relayUrl: String,
        force: Boolean = false, targetMacId: String? = null,
        p256dh: String? = null, auth: String? = null,
    )
    suspend fun unregisterPush(macId: String? = null)
    suspend fun startFcmProbe(macId: String, delaySecs: Int = 12): String
    suspend fun startPushProbe(macId: String, delaySecs: Int = 12): String = startFcmProbe(macId, delaySecs)
    suspend fun onIncomingPushDeliver(macId: String, deliver: PushDeliver)
    suspend fun flushPendingProbeAcks()

    suspend fun openWatch(macId: String, agentKey: String)
    suspend fun closeWatch(macId: String, agentKey: String)
    suspend fun setFollow(macId: String, agentKey: String, enabled: Boolean)
    suspend fun sendInterject(
        macId: String, agentKey: String, text: String, files: List<String> = emptyList(),
        expectedRevision: ULong? = null, clientMsgId: String = randomMsgId(),
    ): String
    suspend fun clearInterject(macId: String, agentKey: String): String
    suspend fun queryInterject(
        macId: String, agentKey: String, editable: Boolean = false, take: Boolean = false, clientMsgId: String? = null,
    )
    suspend fun loadTaskOptions(macId: String)
    suspend fun loadTaskSkills(macId: String, workspaceId: String, agentKind: String)
    suspend fun loadTaskTodos(macId: String, workspaceId: String)
    suspend fun createTask(macId: String, task: TaskCreate): String
    suspend fun setMode(macIds: Collection<String>, mode: ComputerMode, instruction: String? = null)
    suspend fun setSessionAway(macId: String, agentKey: String, mode: String)

    suspend fun selectTodoSource(source: TodoSource)
    suspend fun refreshTodos()
    suspend fun loadTodoList(projectId: String)
    suspend fun loadTodoDetail(todoId: String)
    suspend fun addTodo(projectId: String, text: String, auto: Boolean = false): String
    suspend fun updateTodo(projectId: String, todoId: String, text: String, auto: Boolean? = null): String
    suspend fun setTodoReminderOnly(projectId: String, todoId: String, on: Boolean): String
    suspend fun completeTodo(projectId: String, todoId: String): String
    suspend fun deleteTodo(projectId: String, todoId: String): String
    suspend fun restoreTodo(projectId: String, todoId: String): String
    suspend fun reorderTodos(projectId: String, order: List<String>): String
    suspend fun addTodoNote(projectId: String, todoId: String, text: String): String
    suspend fun releaseTodoClaim(projectId: String, todoId: String): String

    suspend fun fetchSessionHistory(macId: String, agentKey: String, beforeId: String? = null)
    suspend fun fetchHistoryExchange(macId: String, requestId: String): SessionExchange?
    suspend fun fetchSessionTitleHistory(macId: String, agentKey: String)
    suspend fun editSessionMark(macId: String, agentKey: String, mark: MarkView?): String
    suspend fun editSessionTitle(macId: String, agentKey: String, title: String): String
    suspend fun deleteLocalHistory(id: String)
    suspend fun clearLocalHistory()
}

/** Both backends receive the same normalized commands, including the same logical retry IDs. */
abstract class BackendOperations : RemoteBackend {
    protected abstract suspend fun submit(macId: String, message: WireMessage)
    protected abstract suspend fun todo(message: WireMessage)

    override suspend fun submitAnswer(
        macId: String, requestId: String, answers: List<AnswerItem>, action: String, todoIds: List<String>,
        directive: AnswerDirective?, annotations: List<AnnotationItem>,
        attachmentAnnotations: List<AttachmentAnnotationGroup>, wake: Boolean,
    ): String {
        require(answers.sumOf { it.images.size + it.files.size } <= MAX_REPLY_ATTACHMENTS)
        val id = randomMsgId()
        submit(macId, AnswerSubmit(id, requestId, action, answers, todoIds, directive, annotations, attachmentAnnotations, wake))
        return id
    }

    override suspend fun submitConfirm(
        macId: String, requestId: String, wireIndex: Int?, dismiss: Boolean, input: String?,
    ): String {
        val id = randomMsgId()
        submit(macId, ConfirmDecide(id, requestId, wireIndex, dismiss, input))
        return id
    }

    override suspend fun cancelRequest(macId: String, requestId: String): String =
        if (state.value.request(macId, requestId)?.view?.confirm != null) {
            submitConfirm(macId, requestId, dismiss = true)
        } else submitAnswer(macId, requestId, emptyList(), action = "cancel")

    override suspend fun ackNotesBatch(macId: String, requestIds: List<String>): String {
        val ids = requestIds.distinct()
        require(ids.size in 1..MAX_NOTE_ACK_BATCH)
        val batch = randomMsgId()
        if (state.value.macs[macId]?.caps?.batchNoteAck == true) {
            submit(macId, NoteAckBatch(batch, ids))
        } else {
            for (id in ids) submit(macId, AnswerSubmit("$batch:$id", id, "send", listOf(AnswerItem(0, listOf(0)))))
        }
        return batch
    }

    override suspend fun takeSlot(macId: String) = submit(macId, SlotTake(randomMsgId()))
    override suspend fun openWatch(macId: String, agentKey: String) = submit(macId, WatchOpen(agentKey))
    override suspend fun closeWatch(macId: String, agentKey: String) = submit(macId, WatchClose(agentKey))
    override suspend fun setFollow(macId: String, agentKey: String, enabled: Boolean) =
        submit(macId, FollowSet(randomMsgId(), agentKey, enabled))

    override suspend fun sendInterject(
        macId: String, agentKey: String, text: String, files: List<String>, expectedRevision: ULong?, clientMsgId: String,
    ): String {
        submit(macId, InterjectSend(clientMsgId, agentKey, text, files, expectedRevision))
        return clientMsgId
    }

    override suspend fun clearInterject(macId: String, agentKey: String): String {
        val id = randomMsgId()
        submit(macId, InterjectClear(id, agentKey))
        return id
    }

    override suspend fun queryInterject(
        macId: String, agentKey: String, editable: Boolean, take: Boolean, clientMsgId: String?,
    ) = submit(macId, InterjectQuery(agentKey, editable.takeIf { it }, take.takeIf { it }, clientMsgId))

    override suspend fun loadTaskOptions(macId: String) = submit(macId, TaskOptionsGet(randomMsgId()))
    override suspend fun loadTaskSkills(macId: String, workspaceId: String, agentKind: String) =
        submit(macId, TaskSkillsGet(randomMsgId(), workspaceId, agentKind))
    override suspend fun loadTaskTodos(macId: String, workspaceId: String) = submit(macId, TaskTodosGet(workspaceId))

    override suspend fun createTask(macId: String, task: TaskCreate): String {
        require(task.skills.size <= MAX_TASK_SKILLS && task.files.orEmpty().size <= MAX_REPLY_ATTACHMENTS)
        submit(macId, task.copy(mark = task.mark?.let { requireNotNull(SessionMarkValidator.normalize(it)) }))
        return task.clientMsgId
    }

    override suspend fun setMode(macIds: Collection<String>, mode: ComputerMode, instruction: String?) {
        val note = instruction?.trim()?.takeIf { mode == ComputerMode.AWAY && it.isNotEmpty() }
        require(note == null || note.codePointCount(0, note.length) <= 500)
        for (id in macIds.distinct()) {
            val mac = state.value.macs.getValue(id)
            check(mac.canSet(mode))
            val mute = when {
                mode == ComputerMode.PAUSED -> true
                mac.mode == ComputerMode.PAUSED -> false
                else -> null
            }
            submit(id, AwaySet(randomMsgId(), mode == ComputerMode.AWAY, note, mute))
        }
    }

    override suspend fun setSessionAway(macId: String, agentKey: String, mode: String) {
        val session = state.value.agents[macId]?.get(agentKey)?.sessionId ?: agentKey.substringAfter(':')
        submit(macId, AwaySessionSet(randomMsgId(), session, mode))
    }

    override suspend fun editSessionMark(macId: String, agentKey: String, mark: MarkView?): String {
        val normalized = mark?.let { requireNotNull(SessionMarkValidator.normalize(it)) { "Invalid session mark" } }
        val id = randomMsgId()
        submit(macId, SessionEdit(id, agentKey, SessionEditOp.SET_MARK, mark = normalized))
        return id
    }

    override suspend fun editSessionTitle(macId: String, agentKey: String, title: String): String {
        val name = title.trim()
        require(name.codePointCount(0, name.length) in 1..SESSION_TITLE_MAX_CHARS)
        val id = randomMsgId()
        submit(macId, SessionEdit(id, agentKey, SessionEditOp.SET_TITLE, title = name))
        return id
    }

    override suspend fun loadTodoList(projectId: String) = todo(TodoListGet(projectId))
    override suspend fun loadTodoDetail(todoId: String) = todo(TodoGet(todoId))
    override suspend fun addTodo(projectId: String, text: String, auto: Boolean) =
        change(projectId, "add", text = text, auto = auto)
    override suspend fun updateTodo(projectId: String, todoId: String, text: String, auto: Boolean?) =
        change(projectId, "edit", todoId, text, auto)
    override suspend fun setTodoReminderOnly(projectId: String, todoId: String, on: Boolean) =
        change(projectId, "remind", todoId, on = on)
    override suspend fun completeTodo(projectId: String, todoId: String) = change(projectId, "complete", todoId)
    override suspend fun deleteTodo(projectId: String, todoId: String) = change(projectId, "remove", todoId)
    override suspend fun restoreTodo(projectId: String, todoId: String) = change(projectId, "restore", todoId)
    override suspend fun reorderTodos(projectId: String, order: List<String>) = change(projectId, "reorder", order = order)
    override suspend fun addTodoNote(projectId: String, todoId: String, text: String) = change(projectId, "note", todoId, text)
    override suspend fun releaseTodoClaim(projectId: String, todoId: String) = change(projectId, "release", todoId)

    private suspend fun change(
        project: String, op: String, id: String? = null, text: String? = null,
        auto: Boolean? = null, order: List<String>? = null, on: Boolean? = null,
    ): String {
        val value = text?.trim()
        require(value == null || value.codePointCount(0, value.length) in 1..TODO_TEXT_MAX_CHARS)
        val operation = TodoOperation(randomMsgId(), project, op, id, value, auto, order, on = on)
        todo(operation)
        return operation.clientMsgId
    }

    override suspend fun fetchInlineAssetLink(macId: String, requestId: String, refKey: String): AssetRef? {
        val view = state.value.request(macId, requestId)?.view ?: return null
        return view.inlineAssets.firstOrNull { refKey in it.refKeys }?.asset
    }
}
