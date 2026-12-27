package com.naituw.humaninloop.android.ui.agents

import android.net.Uri
import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.RocketLaunch
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.SessionAvatarWithMark
import com.naituw.humaninloop.engine.EngineEvent
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.protocol.TaskCreate
import com.naituw.humaninloop.protocol.TaskStatus
import com.naituw.humaninloop.protocol.WireType
import kotlinx.coroutines.launch

internal class TaskLaunch(val macId: String, val task: TaskCreate, val files: List<Uri> = emptyList()) {
    var confirmed = false
}

/** TaskStatus omits the Mac and request body. Keep both until the session appears or the user dismisses it. */
internal class AgentLaunches(controller: AppController) : ViewModel() {
    private val requests = mutableStateMapOf<String, TaskLaunch>()
    private val dismissed = mutableStateMapOf<String, Boolean>()

    init {
        viewModelScope.launch {
            controller.events.collect { event ->
                if (event is EngineEvent.MacUnpaired) {
                    requests.entries.removeAll { event.macId == null || it.value.macId == event.macId }
                }
            }
        }
    }

    fun track(launch: TaskLaunch) {
        requests[launch.task.clientMsgId] = launch
    }

    fun dismiss(id: String) {
        requests.remove(id)
        dismissed[id] = true
    }

    fun request(state: EngineState, id: String): TaskLaunch? = requests[id] ?: state.outbox
        .firstOrNull { it.clientMsgId == id && it.type == WireType.TASK_CREATE }
        ?.let { TaskLaunch(it.macId, it.message() as TaskCreate) }

    fun unresolved(state: EngineState) = state.tasks.values.filter { status ->
        val id = status.clientMsgId
        id !in dismissed && !status.isListed(state, requests[id]?.macId)
    }.asReversed()

    fun reconcile(state: EngineState): Boolean {
        var launched = false
        for ((id, status) in state.tasks) {
            if (id in dismissed) continue
            val request = requests[id]
            if (request != null && !request.confirmed && status.stage in listOf("launched", "watching", "unmatched")) {
                launched = true
                request.confirmed = true
            }
            if (status.isListed(state, request?.macId)) dismiss(id)
        }
        return launched
    }
}

internal fun TaskStatus.isListed(state: EngineState, macId: String?): Boolean {
    if (stage != "launched" && stage != "watching") return false
    val key = agentKey ?: return false
    return if (macId == null) state.agents.values.any { key in it } else key in state.agents[macId].orEmpty()
}

internal val TaskStatus.uncertain: Boolean get() =
    stage == "lost" || stage == "unknown" || (stage == "failed" && reason in listOf("connection", "interrupted", "conflict"))

internal val TaskStatus.terminal: Boolean get() = uncertain || stage == "failed" || stage == "unmatched"

@Composable
internal fun launchStatus(status: TaskStatus?, unknown: Boolean = status?.uncertain == true): String =
    stringResource(when {
        unknown -> R.string.status_connection_error
        status?.stage == "failed" -> R.string.error_action_failed
        status?.stage == "unmatched" -> R.string.history_no_matches
        status?.stage == "watching" || status?.stage == "launched" -> R.string.agent_detail_waiting_list
        status?.stage == "accepted" -> R.string.action_received
        status?.stage == "launching" -> R.string.new_task_start
        else -> R.string.request_waiting_mac
    })

@Composable
internal fun LaunchRow(
    status: TaskStatus,
    launch: TaskLaunch?,
    macName: String?,
    onOpen: () -> Unit,
    onDismiss: () -> Unit,
) {
    val task = launch?.task
    val title = task?.text?.takeIf { it.isNotBlank() } ?: status.launchTarget ?: task?.agentKind
        ?: stringResource(R.string.new_task_title)
    Surface(
        onClick = onOpen, enabled = launch != null, shape = MaterialTheme.shapes.large,
        color = MaterialTheme.colorScheme.surfaceContainerLowest,
        contentColor = MaterialTheme.colorScheme.onSurface,
    ) {
        Row(
            Modifier.fillMaxWidth().padding(start = 14.dp, end = 6.dp, top = 10.dp, bottom = 10.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically,
        ) {
            if (task != null) SessionAvatarWithMark(task.agentKind, size = 34.dp, showLabel = false)
            else Icon(Icons.Rounded.RocketLaunch, null, tint = MaterialTheme.colorScheme.primary)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(title, style = MaterialTheme.typography.titleSmall, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text(
                    listOfNotNull(macName, launchStatus(status)).joinToString(" · "),
                    style = MaterialTheme.typography.bodySmall,
                    color = if (status.terminal) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (status.terminal) {
                IconButton(onClick = onDismiss) {
                    Icon(Icons.Rounded.Close, stringResource(R.string.action_dismiss))
                }
            } else {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    CircularProgressIndicator(Modifier.padding(end = 4.dp).size(18.dp), strokeWidth = 2.dp)
                    if (status.stage == "launched" || status.stage == "watching") {
                        IconButton(onClick = onDismiss) {
                            Icon(Icons.Rounded.Close, stringResource(R.string.action_dismiss))
                        }
                    }
                }
            }
        }
    }
}
