package com.naituw.humaninloop.android.ui

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckBox
import androidx.compose.material.icons.rounded.Computer
import androidx.compose.material.icons.rounded.History
import androidx.compose.material.icons.rounded.Inbox
import androidx.compose.material.icons.rounded.SmartToy
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Text
import androidx.compose.material3.VerticalDivider
import androidx.compose.material3.windowsizeclass.WindowSizeClass
import androidx.compose.material3.windowsizeclass.WindowWidthSizeClass
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.DeepLinkTarget
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.agents.AgentDetailScreen
import com.naituw.humaninloop.android.ui.agents.AgentsScreen
import com.naituw.humaninloop.android.ui.common.AwayActiveBanner
import com.naituw.humaninloop.android.ui.history.HistoryScreen
import com.naituw.humaninloop.android.ui.inbox.InboxScreen
import com.naituw.humaninloop.android.ui.macs.MacsSettingsScreen
import com.naituw.humaninloop.android.ui.marks.SessionMarkEditorSheet
import com.naituw.humaninloop.android.ui.request.RequestDetailScreen
import com.naituw.humaninloop.android.ui.todos.TodosScreen
import com.naituw.humaninloop.engine.AgentKey
import com.naituw.humaninloop.engine.EngineEvent
import com.naituw.humaninloop.engine.RequestKey

enum class RootTab(val labelRes: Int, val icon: ImageVector) {
    INBOX(R.string.tab_inbox, Icons.Rounded.Inbox),
    AGENTS(R.string.tab_agents, Icons.Rounded.SmartToy),
    TODOS(R.string.tab_todos, Icons.Rounded.CheckBox),
    HISTORY(R.string.tab_history, Icons.Rounded.History),
    MACS(R.string.tab_macs, Icons.Rounded.Computer),
}

private data class MarkEditTarget(
    val macId: String,
    val agentKey: String,
    val initialTitle: String?,
)

@Composable
fun RootScaffold(
    controller: AppController,
    windowSizeClass: WindowSizeClass,
    modifier: Modifier = Modifier,
) {
    val state by controller.state.collectAsState()
    val deepLink by controller.deepLink.collectAsState()
    val snackbarHostState = remember { SnackbarHostState() }

    var activeTab by rememberSaveable { mutableStateOf(RootTab.INBOX) }
    var selectedRequest by remember { mutableStateOf<RequestKey?>(null) }
    var selectedAgent by remember { mutableStateOf<AgentKey?>(null) }
    var initialTodoId by remember { mutableStateOf<String?>(null) }
    var initialTodoMacId by remember { mutableStateOf<String?>(null) }
    var openPairingOnMacs by remember { mutableStateOf(false) }
    var markEditTarget by remember { mutableStateOf<MarkEditTarget?>(null) }

    val isExpanded = windowSizeClass.widthSizeClass != WindowWidthSizeClass.Compact
    val unreadInboxCount = state.inbox.count { !it.locallyDismissedWhileOffline }
    val showCompactBottomBar = !isExpanded && when (activeTab) {
        RootTab.INBOX -> selectedRequest == null
        RootTab.AGENTS -> selectedAgent == null
        else -> true
    }

    LaunchedEffect(deepLink) {
        when (val target = deepLink) {
            is DeepLinkTarget.Request -> {
                selectedAgent = null
                activeTab = RootTab.INBOX
                selectedRequest = RequestKey(target.macId, target.requestId)
                controller.consumeDeepLink()
            }
            is DeepLinkTarget.Agent -> {
                selectedRequest = null
                activeTab = RootTab.AGENTS
                selectedAgent = AgentKey(target.macId, target.agentKey)
                controller.consumeDeepLink()
            }
            is DeepLinkTarget.Todo -> {
                selectedRequest = null
                selectedAgent = null
                activeTab = RootTab.TODOS
                initialTodoId = target.todoId
                initialTodoMacId = target.macId
                controller.consumeDeepLink()
            }
            null -> Unit
        }
    }

    val openMarkEditor: (String, String, String?) -> Unit = { macId, agentKey, title ->
        markEditTarget = MarkEditTarget(macId, agentKey, title)
    }

    val openRequestFromAnywhere: (RequestKey) -> Unit = { key ->
        selectedAgent = null
        activeTab = RootTab.INBOX
        selectedRequest = key
    }

    val openAgentFromAnywhere: (AgentKey) -> Unit = { key ->
        selectedRequest = null
        activeTab = RootTab.AGENTS
        selectedAgent = key
    }

    val openTodoFromAnywhere: (String?, String) -> Unit = { macId, todoId ->
        selectedRequest = null
        selectedAgent = null
        activeTab = RootTab.TODOS
        initialTodoId = todoId
        initialTodoMacId = macId
    }

    val openPairingFromInbox: () -> Unit = {
        selectedRequest = null
        selectedAgent = null
        activeTab = RootTab.MACS
        openPairingOnMacs = true
    }

    LaunchedEffect(controller) {
        controller.events.collect { event ->
            when (event) {
                is EngineEvent.Error -> snackbarHostState.showSnackbar(event.reason)
                is EngineEvent.Follow -> {
                    val macName = state.macs[event.macId]?.displayName ?: event.macId
                    val label = event.event.title.ifBlank { event.event.agentKey }
                    val msg = "$macName · $label (${event.event.kind})"
                    val result = snackbarHostState.showSnackbar(
                        message = msg,
                        actionLabel = "Open",
                        duration = SnackbarDuration.Long,
                    )
                    if (result == SnackbarResult.ActionPerformed) {
                        openAgentFromAnywhere(AgentKey(event.macId, event.event.agentKey))
                    }
                }
                else -> Unit
            }
        }
    }

    Scaffold(
        modifier = modifier.fillMaxSize(),
        snackbarHost = { SnackbarHost(snackbarHostState) },
        bottomBar = {
            if (showCompactBottomBar) {
                NavigationBar {
                    RootTab.entries.forEach { tab ->
                        NavigationBarItem(
                            selected = activeTab == tab,
                            onClick = {
                                if (!isExpanded) {
                                    if (tab != RootTab.INBOX) selectedRequest = null
                                    if (tab != RootTab.AGENTS) selectedAgent = null
                                }
                                activeTab = tab
                            },
                            icon = {
                                if (tab == RootTab.INBOX && unreadInboxCount > 0) {
                                    BadgedBox(badge = { Badge { Text(unreadInboxCount.toString()) } }) {
                                        Icon(tab.icon, contentDescription = stringResource(tab.labelRes))
                                    }
                                } else {
                                    Icon(tab.icon, contentDescription = stringResource(tab.labelRes))
                                }
                            },
                            label = { Text(stringResource(tab.labelRes)) },
                        )
                    }
                }
            }
        },
    ) { innerPadding ->
        Row(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding),
        ) {
            if (isExpanded) {
                NavigationRail {
                    RootTab.entries.forEach { tab ->
                        NavigationRailItem(
                            selected = activeTab == tab,
                            onClick = { activeTab = tab },
                            icon = {
                                if (tab == RootTab.INBOX && unreadInboxCount > 0) {
                                    BadgedBox(badge = { Badge { Text(unreadInboxCount.toString()) } }) {
                                        Icon(tab.icon, contentDescription = stringResource(tab.labelRes))
                                    }
                                } else {
                                    Icon(tab.icon, contentDescription = stringResource(tab.labelRes))
                                }
                            },
                            label = { Text(stringResource(tab.labelRes)) },
                        )
                    }
                }
                VerticalDivider()
            }

            Column(modifier = Modifier.weight(1f).fillMaxHeight()) {
                AwayActiveBanner(controller = controller, state = state)
                HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)

                Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
                    when (activeTab) {
                        RootTab.INBOX -> {
                            if (isExpanded) {
                                Row(Modifier.fillMaxSize()) {
                                    InboxScreen(
                                        controller = controller,
                                        state = state,
                                        selectedRequest = selectedRequest,
                                        onOpenRequest = { selectedRequest = it },
                                        onOpenPairing = openPairingFromInbox,
                                        onOpenAgent = openAgentFromAnywhere,
                                        onEditSessionMark = openMarkEditor,
                                        modifier = Modifier.weight(0.42f).fillMaxHeight(),
                                    )
                                    VerticalDivider()
                                    val activeReq = selectedRequest
                                    if (activeReq != null) {
                                        RequestDetailScreen(
                                            controller = controller,
                                            state = state,
                                            requestKey = activeReq,
                                            onBack = { selectedRequest = null },
                                            onSwitchRequest = { selectedRequest = it },
                                            onOpenAgent = openAgentFromAnywhere,
                                            onOpenTodo = { todoId -> openTodoFromAnywhere(activeReq.macId, todoId) },
                                            onEditSessionMark = openMarkEditor,
                                            modifier = Modifier.weight(0.58f).fillMaxHeight(),
                                        )
                                    } else {
                                        EmptyDetailPlaceholder(
                                            text = stringResource(R.string.inbox_empty_body),
                                            modifier = Modifier.weight(0.58f).fillMaxHeight(),
                                        )
                                    }
                                }
                            } else {
                                val activeReq = selectedRequest
                                if (activeReq != null) {
                                    RequestDetailScreen(
                                        controller = controller,
                                        state = state,
                                        requestKey = activeReq,
                                        onBack = { selectedRequest = null },
                                        onSwitchRequest = { selectedRequest = it },
                                        onOpenAgent = openAgentFromAnywhere,
                                        onOpenTodo = { todoId -> openTodoFromAnywhere(activeReq.macId, todoId) },
                                        onEditSessionMark = openMarkEditor,
                                    )
                                } else {
                                    InboxScreen(
                                        controller = controller,
                                        state = state,
                                        selectedRequest = null,
                                        onOpenRequest = { selectedRequest = it },
                                        onOpenPairing = openPairingFromInbox,
                                        onOpenAgent = openAgentFromAnywhere,
                                        onEditSessionMark = openMarkEditor,
                                    )
                                }
                            }
                        }

                        RootTab.AGENTS -> {
                            if (isExpanded) {
                                Row(Modifier.fillMaxSize()) {
                                    AgentsScreen(
                                        controller = controller,
                                        state = state,
                                        selectedAgent = selectedAgent,
                                        onSelectAgent = { selectedAgent = it },
                                        onOpenRequest = openRequestFromAnywhere,
                                        onEditSessionMark = openMarkEditor,
                                        modifier = Modifier.weight(0.42f).fillMaxHeight(),
                                    )
                                    VerticalDivider()
                                    val activeAgent = selectedAgent
                                    if (activeAgent != null) {
                                        AgentDetailScreen(
                                            controller = controller,
                                            state = state,
                                            agentKey = activeAgent,
                                            onBack = { selectedAgent = null },
                                            onOpenRequest = openRequestFromAnywhere,
                                            onEditSessionMark = openMarkEditor,
                                            modifier = Modifier.weight(0.58f).fillMaxHeight(),
                                        )
                                    } else {
                                        EmptyDetailPlaceholder(
                                            text = "Select an Agent session to inspect live output or send a message.",
                                            modifier = Modifier.weight(0.58f).fillMaxHeight(),
                                        )
                                    }
                                }
                            } else {
                                val activeAgent = selectedAgent
                                if (activeAgent != null) {
                                    AgentDetailScreen(
                                        controller = controller,
                                        state = state,
                                        agentKey = activeAgent,
                                        onBack = { selectedAgent = null },
                                        onOpenRequest = openRequestFromAnywhere,
                                        onEditSessionMark = openMarkEditor,
                                    )
                                } else {
                                    AgentsScreen(
                                        controller = controller,
                                        state = state,
                                        selectedAgent = null,
                                        onSelectAgent = { selectedAgent = it },
                                        onOpenRequest = openRequestFromAnywhere,
                                        onEditSessionMark = openMarkEditor,
                                    )
                                }
                            }
                        }

                        RootTab.TODOS -> TodosScreen(
                            controller = controller,
                            state = state,
                            initialTodoId = initialTodoId,
                            initialTodoMacId = initialTodoMacId,
                        )

                        RootTab.HISTORY -> HistoryScreen(
                            controller = controller,
                            state = state,
                            onOpenAgent = openAgentFromAnywhere,
                            onEditSessionMark = openMarkEditor,
                        )

                        RootTab.MACS -> MacsSettingsScreen(
                            controller = controller,
                            state = state,
                            initialOpenPairing = openPairingOnMacs,
                            onConsumedOpenPairing = { openPairingOnMacs = false },
                        )
                    }
                }
            }
        }
    }

    markEditTarget?.let { target ->
        SessionMarkEditorSheet(
            controller = controller,
            state = state,
            macId = target.macId,
            agentKey = target.agentKey,
            initialTitle = target.initialTitle,
            onDismiss = { markEditTarget = null },
        )
    }
}

@Composable
private fun EmptyDetailPlaceholder(text: String, modifier: Modifier = Modifier) {
    Box(modifier = modifier.padding(24.dp), contentAlignment = Alignment.Center) {
        Text(
            text = text,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}
