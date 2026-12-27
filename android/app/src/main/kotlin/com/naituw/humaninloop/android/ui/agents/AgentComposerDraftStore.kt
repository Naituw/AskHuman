package com.naituw.humaninloop.android.ui.agents

import android.net.Uri
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.engine.AgentKey
import com.naituw.humaninloop.engine.EngineEvent
import com.naituw.humaninloop.engine.RemoteBackend
import com.naituw.humaninloop.protocol.InterjectAck
import com.naituw.humaninloop.protocol.InterjectState
import com.naituw.humaninloop.protocol.randomMsgId
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/** Keep the event subscription alive while the user visits another tab or session. */
internal object AgentComposerDraftStore {
    private val drafts = mutableMapOf<AgentKey, AgentComposerDraft>()
    private var observing = false

    fun get(controller: AppController, key: AgentKey): AgentComposerDraft {
        if (!observing) {
            observing = true
            controller.scope.launch {
                controller.events.collect { event ->
                    when (event) {
                        is EngineEvent.InterjectResult ->
                            drafts[AgentKey(event.macId, event.ack.agentKey)]?.onResult(event.ack)
                        is EngineEvent.InterjectConsumed ->
                            drafts[AgentKey(event.macId, event.agentKey)]?.onConsumed()
                        is EngineEvent.MacUnpaired ->
                            drafts.keys.removeAll { event.macId == null || it.macId == event.macId }
                        else -> Unit
                    }
                }
            }
        }
        return drafts.getOrPut(key) { AgentComposerDraft(key, controller.backend, controller.scope) }
    }
}

private val uncertainReasons = setOf("desktopUnknown", "controlUnknown", "interrupted", "conflict", "terminalLeftover")

internal class AgentComposerDraft(
    private val key: AgentKey,
    private val backend: RemoteBackend,
    private val scope: CoroutineScope,
) {
    var text by mutableStateOf("")
    var files by mutableStateOf<List<Uri>>(emptyList())
    var pendingId by mutableStateOf<String?>(null)
    var uploadIds: List<String> = emptyList()
    var recallId by mutableStateOf<String?>(null)
    var recalling by mutableStateOf(false)
    private var clearOpId: String? = null
    var withdrawing by mutableStateOf(false)
    var review by mutableStateOf(false)
    var delivery by mutableStateOf<Int?>(null)
    var error by mutableStateOf<Int?>(null)
    var lastSuccessId by mutableStateOf<String?>(null)
    private var queued = false

    fun releaseUploads() {
        val ids = uploadIds
        uploadIds = emptyList()
        scope.launch { ids.forEach { backend.cancelUpload(key.macId, it) } }
    }

    fun onResult(ack: InterjectAck) {
        if (ack.clientMsgId != pendingId) return
        pendingId = null
        error = null
        delivery = null
        review = ack.reason in uncertainReasons || ack.status == "unknown"
        when {
            review -> Unit
            ack.status in listOf("accepted", "delivered", "queued") -> {
                text = ""
                files = emptyList()
                queued = ack.status == "queued"
                delivery = when {
                    ack.notificationRegistered == false -> R.string.agent_detail_sent_no_notify
                    queued -> null
                    else -> R.string.action_received
                }
                lastSuccessId = ack.clientMsgId
            }
            else -> error = messageProblem(ack.reason)
        }
        releaseUploads()
    }

    fun onConsumed() {
        if (withdrawing || (queued && delivery == null)) delivery = R.string.agent_detail_already_read
        clearOpId = null
        withdrawing = false
        queued = false
    }

    fun withdraw() {
        withdrawing = true
        error = null
        delivery = null
        scope.launch {
            agentAction({ error = it; withdrawing = false }) {
                val id = backend.clearInterject(key.macId, key.agentKey)
                // Consumption can arrive while the backend is still returning the operation ID.
                if (!withdrawing) return@agentAction
                clearOpId = id
                val result = withTimeoutOrNull(8_000) {
                    backend.state.first { it.interjects[key]?.clientMsgId == id }.interjects[key]
                }
                if (clearOpId != id) return@agentAction
                if (result != null && result.clientMsgId == clearOpId && result.pending == 0uL) {
                    delivery = R.string.agent_detail_withdrawn
                    queued = false
                } else {
                    error = R.string.error_action_failed
                }
                clearOpId = null
                withdrawing = false
            }
        }
    }

    fun recall() {
        recalling = true
        error = null
        val id = recallId ?: randomMsgId()
        recallId = id
        scope.launch {
            agentAction({ error = it }) {
                val before = backend.state.value.interjects[key]
                backend.queryInterject(key.macId, key.agentKey, editable = true, take = true, clientMsgId = id)
                val reply = withTimeoutOrNull(8_000) {
                    backend.state.first { state ->
                        val item = state.interjects[key]
                        item != null && (item.clientMsgId == id || (item != before && item.recalled != null))
                    }.interjects[key]
                }
                if (reply == null) error = R.string.request_waiting_mac else acceptRecall(reply)
            }
            recalling = false
        }
    }

    private fun acceptRecall(reply: InterjectState) {
        recallId = null
        when (reply.recalled) {
            null, 0uL -> error = R.string.error_action_failed
            else -> {
                text = listOf(reply.text.orEmpty(), text).filter { it.isNotBlank() }.joinToString("\n\n")
                delivery = R.string.inbox_draft
                queued = false
            }
        }
    }
}

internal fun messageProblem(reason: String?) = when (reason) {
    "notFound", "ended" -> R.string.agent_detail_gone
    "desktopDisconnected" -> R.string.mac_offline_banner
    "controlStarting" -> R.string.request_waiting_mac
    "terminalDraft" -> R.string.inbox_draft
    "silent" -> R.string.agents_badge_silent
    else -> R.string.agent_detail_cannot_receive
}
