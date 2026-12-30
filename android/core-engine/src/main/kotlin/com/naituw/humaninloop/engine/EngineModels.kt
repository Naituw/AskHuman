package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.*
import com.naituw.humaninloop.transport.MqttTransportVia

sealed interface ConnectionState {
    data object Disconnected : ConnectionState
    data object Connecting : ConnectionState
    data class Connected(val via: MqttTransportVia) : ConnectionState
    data class Error(val reason: String, val permanent: Boolean = false) : ConnectionState
}

data class FeatureCapabilities(
    val binary: Boolean = true,
    val compression: Boolean = true,
    val inlineSnapshot: Boolean = true,
    val trafficUsage: Boolean = true,
    val bgMqttPush: Boolean = true,
    val inlineAssets: Boolean = true,
    val lifecycleResults: Boolean = true,
    val leanAgents: Boolean = true,
    val leanWatch: Boolean = true,
    val messageRefs: Boolean = true,
    val agentRefs: Boolean = true,
    val sessionMarks: Boolean = true,
) {
    internal fun available(caps: Caps): Caps = when (this) {
        M1 -> Caps(
            newTask = false, interject = false, watch = false,
            notes = caps.notes, batchNoteAck = caps.batchNoteAck, assetPreview = caps.assetPreview,
            binary = caps.binary, trafficUsage = caps.trafficUsage, bgMqttPush = caps.bgMqttPush,
            pushProbe = caps.pushProbe, unifiedPush = caps.unifiedPush,
        )
        M2 -> caps.copy(todos = false, answerTodos = false, sessionHistory = false, historyPictures = false,
            messageRefs = false, agentRefs = false, sessionMarks = false)
        else -> caps
    }

    companion object {
        val M1 = FeatureCapabilities(
            inlineAssets = false, lifecycleResults = false, leanAgents = false,
            leanWatch = false, messageRefs = false, agentRefs = false, sessionMarks = false,
        )
        val M2 = FeatureCapabilities(messageRefs = false, agentRefs = false, sessionMarks = false)
        val FULL = FeatureCapabilities()
    }
}

enum class PairingStage { WAITING, SAS, CONFIRMING, DONE, FAILED }

data class PairingSession(
    val stage: PairingStage,
    val macId: String? = null,
    val macName: String? = null,
    val sasCode: String? = null,
    val expiresAtSec: Long? = null,
    val reason: String? = null,
)

enum class ComputerMode { NORMAL, AWAY, PAUSED }

// A single target has no checkbox. Eligibility is rechecked separately when the connection changes.
fun List<MacRuntimeState>.initialModeSelection(mode: ComputerMode): Set<String> {
    singleOrNull()?.let { return setOf(it.macId) }
    return filter { mode == ComputerMode.AWAY && it.mode == ComputerMode.NORMAL && it.canSet(mode) }
        .map { it.macId }.toSet()
}

data class MacRuntimeState(
    val macId: String,
    val name: String,
    val aliasName: String? = null,
    val icon: String? = null,
    val online: Boolean = false,
    val epoch: String? = null,
    val caps: Caps = Caps(false, false, false),
    val slot: SlotInfo? = null,
    val away: AwayState? = null,
    val pendingCount: Int = 0,
    val pushState: PushState? = null,
    val probeStatus: String? = null,
    val lastSeenAtMs: Long? = null,
    val marks: Map<String, MarkEntry> = emptyMap(),
    val marksRev: ULong? = null,
    val syncDeferred: Boolean = false,
    val fullSynced: Boolean = false,
    val isDirect: Boolean = false,
    val directAccelerated: Boolean = false,
    val directAddress: String? = null,
) {
    val displayName get() = aliasName ?: name
    val mode: ComputerMode get() = when {
        away?.muteAll == true -> ComputerMode.PAUSED
        away?.global != null -> ComputerMode.AWAY
        else -> ComputerMode.NORMAL
    }
    fun canSet(mode: ComputerMode) = online && caps.away && (mode != ComputerMode.PAUSED || away?.muteAll != null)
    val viaDirect get() = isDirect || directAccelerated
    val bgMqttSupported get() = caps.bgMqttPush
    val notificationReady get() = online && bgMqttSupported
}

data class RequestKey(val macId: String, val requestId: String)
data class AgentKey(val macId: String, val agentKey: String)

data class InboxItem(
    val macId: String,
    val summary: RequestSummary,
    val view: RequestView? = null,
    val unread: Boolean = true,
    val hasDraft: Boolean = false,
    val locallyDismissedWhileOffline: Boolean = false,
) {
    val requestId get() = summary.id
    val key get() = RequestKey(macId, requestId)
}

data class WatchState(val active: Boolean = false, val frame: WatchFrame? = null, val reason: String? = null)
data class UploadState(
    val macId: String,
    val begin: UploadBegin,
    val nextIndex: ULong = 0u,
    val status: String = "pending",
    val reason: String? = null,
) {
    val complete get() = status == "complete"
}

sealed interface TodoSource {
    data class Mac(val macId: String) : TodoSource
    data object ICloud : TodoSource
}

data class TodoState(
    val proxyMacId: String? = null,
    val projects: TodoProjects? = null,
    val lists: Map<String, ProjectTodos> = emptyMap(),
    val details: Map<String, TodoDetail> = emptyMap(),
    val lastAck: TodoAck? = null,
)

data class EngineState(
    val connection: ConnectionState = ConnectionState.Disconnected,
    val foreground: Boolean = false,
    val deliveryMode: DeliveryMode = DeliveryMode.FOREGROUND_ONLY,
    val pairing: PairingSession? = null,
    val macs: Map<String, MacRuntimeState> = emptyMap(),
    val inbox: List<InboxItem> = emptyList(),
    val activeRequest: RequestKey? = null,
    val outbox: List<OutboxItem> = emptyList(),
    val uploads: Map<String, UploadState> = emptyMap(),
    val agents: Map<String, Map<String, AgentView>> = emptyMap(),
    val watches: Map<AgentKey, WatchState> = emptyMap(),
    val follows: Map<String, Set<String>> = emptyMap(),
    val interjects: Map<AgentKey, InterjectState> = emptyMap(),
    val taskOptions: Map<String, TaskOptions> = emptyMap(),
    val taskSkills: Map<String, TaskSkills> = emptyMap(),
    val taskTodos: Map<String, TaskTodos> = emptyMap(),
    val tasks: Map<String, TaskStatus> = emptyMap(),
    val todoSource: TodoSource = TodoSource.ICloud,
    val todos: Map<TodoSource, TodoState> = emptyMap(),
    val history: List<HistoryEntry> = emptyList(),
    val titleTimelines: List<SavedTitleTimeline> = emptyList(),
    val sessionHistory: Map<AgentKey, List<SessionHistory>> = emptyMap(),
    val historyExchanges: Map<RequestKey, SessionExchange> = emptyMap(),
    val trafficLedger: TrafficLedger = TrafficLedger(),
    val trafficReminder: TrafficReminder? = null,
) {
    val selectedTodos get() = todos[todoSource] ?: TodoState()
    fun request(macId: String, requestId: String) = inbox.find { it.macId == macId && it.requestId == requestId }
}

sealed interface EngineEvent {
    data class NotificationReceived(val macId: String, val deliver: PushDeliver) : EngineEvent {
        val payload get() = deliver.payload
    }
    data class NotificationCancelled(val macId: String, val requestId: String) : EngineEvent
    data class InboxSynced(val macId: String, val activeRequestIds: Set<String>) : EngineEvent
    /** A null ID clears notifications and shared attachments for every Mac. */
    data class MacUnpaired(val macId: String?) : EngineEvent
    data class RequestArrived(val macId: String, val requestId: String) : EngineEvent
    data class RequestFinished(val entry: HistoryEntry) : EngineEvent
    data class PairingFinished(val macId: String) : EngineEvent
    data class Follow(val macId: String, val event: FollowEvent) : EngineEvent
    data class InterjectConsumed(val macId: String, val agentKey: String) : EngineEvent
    data class InterjectResult(val macId: String, val ack: InterjectAck) : EngineEvent
    data class SessionEdited(val macId: String, val result: SessionEditResult) : EngineEvent
    data class TodoResult(val macId: String, val ack: TodoAck) : EngineEvent
    data class Error(val reason: String, val macId: String? = null) : EngineEvent
}
