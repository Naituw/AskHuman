package com.naituw.humaninloop.android.ui

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckBox
import androidx.compose.material.icons.rounded.Computer
import androidx.compose.material.icons.rounded.History
import androidx.compose.material.icons.rounded.Inbox
import androidx.compose.material.icons.rounded.SmartToy
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.material3.NavigationRailItemDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.ScaffoldDefaults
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
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.DeepLinkTarget
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.agents.AgentDetailScreen
import com.naituw.humaninloop.android.ui.agents.AgentsScreen
import com.naituw.humaninloop.android.ui.common.AskHumanMotion
import com.naituw.humaninloop.android.ui.common.AwayBottomStrip
import com.naituw.humaninloop.android.ui.common.PushPopHost
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.history.HistoryScreen
import com.naituw.humaninloop.android.ui.inbox.InboxScreen
import com.naituw.humaninloop.android.ui.inbox.visibleRequests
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

private const val INBOX_ROOT_KEY = "inbox_root"
private const val AGENTS_ROOT_KEY = "agents_root"

private data class MarkEditTarget(
    val macId: String,
    val agentKey: String,
    val initialTitle: String?,
)

// Keep the bar on the root page so a push or pop never resizes either page.
@Composable
internal fun TabRoot(compactBottomBar: (@Composable () -> Unit)?, content: @Composable () -> Unit) {
    Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
        Box(Modifier.weight(1f).fillMaxWidth()) { content() }
        compactBottomBar?.invoke()
    }
}

@Composable
private fun CompactBottomBar(
    controller: AppController,
    activeTab: RootTab,
    onSelectTab: (RootTab) -> Unit,
) {
    val state by controller.state.collectAsState()
    val unreadInboxCount = remember(state.inbox) { state.inbox.count { !it.locallyDismissedWhileOffline } }
    Column(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainerLow)) {
        SoftDivider()
        AwayBottomStrip(controller, state)
        NavigationBar(
            containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
            tonalElevation = 0.dp,
        ) {
            val itemColors = NavigationBarItemDefaults.colors(
                selectedIconColor = MaterialTheme.colorScheme.onPrimaryContainer,
                selectedTextColor = MaterialTheme.colorScheme.onSurface,
                indicatorColor = MaterialTheme.colorScheme.primaryContainer,
                unselectedIconColor = MaterialTheme.colorScheme.onSurfaceVariant,
                unselectedTextColor = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            RootTab.entries.forEach { tab ->
                NavigationBarItem(
                    selected = activeTab == tab,
                    colors = itemColors,
                    onClick = { onSelectTab(tab) },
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
}

@Composable
fun RootScaffold(
    controller: AppController,
    windowSizeClass: WindowSizeClass,
    modifier: Modifier = Modifier,
) {
    val state by controller.state.collectAsState()
    val deepLink by controller.deepLink.collectAsState()
    val snackbarHostState = remember { SnackbarHostState() }
    val reduceMotion = AskHumanMotion.reduceMotion()
    val rootState = rememberSaveableStateHolder()
    var switchDirection by remember { mutableIntStateOf(0) }

    var activeTab by rememberSaveable { mutableStateOf(RootTab.INBOX) }
    var selectedRequestMacId by rememberSaveable { mutableStateOf<String?>(null) }
    var selectedRequestId by rememberSaveable { mutableStateOf<String?>(null) }
    var selectedAgentMacId by rememberSaveable { mutableStateOf<String?>(null) }
    var selectedAgentKey by rememberSaveable { mutableStateOf<String?>(null) }
    // A previous re-tap must not pop a new deep link when the tab re-enters composition.
    var todosPopTick by remember(activeTab) { mutableIntStateOf(0) }
    var historyPopTick by remember(activeTab) { mutableIntStateOf(0) }
    var macsPopTick by remember(activeTab) { mutableIntStateOf(0) }
    var pendingTodoId by rememberSaveable { mutableStateOf<String?>(null) }
    var pendingTodoMacId by rememberSaveable { mutableStateOf<String?>(null) }
    var pendingProbeMacId by rememberSaveable { mutableStateOf<String?>(null) }
    var openPairingOnMacs by remember { mutableStateOf(false) }
    var markEditTarget by remember { mutableStateOf<MarkEditTarget?>(null) }

    val selectedRequest = remember(selectedRequestMacId, selectedRequestId) {
        if (selectedRequestMacId != null && selectedRequestId != null) {
            RequestKey(selectedRequestMacId!!, selectedRequestId!!)
        } else null
    }
    val selectedAgent = remember(selectedAgentMacId, selectedAgentKey) {
        if (selectedAgentMacId != null && selectedAgentKey != null) {
            AgentKey(selectedAgentMacId!!, selectedAgentKey!!)
        } else null
    }
    val setSelectedRequest: (RequestKey?) -> Unit = remember(controller) {
        { key ->
            val current = if (selectedRequestMacId != null && selectedRequestId != null) {
                RequestKey(selectedRequestMacId!!, selectedRequestId!!)
            } else null
            switchDirection = if (current != null && key != null) {
                val pending = controller.state.value.visibleRequests()
                pending.indexOfFirst { it.key == key }.compareTo(pending.indexOfFirst { it.key == current })
            } else 0
            selectedRequestMacId = key?.macId
            selectedRequestId = key?.requestId
        }
    }
    val setSelectedAgent: (AgentKey?) -> Unit = remember {
        { key ->
            selectedAgentMacId = key?.macId
            selectedAgentKey = key?.agentKey
        }
    }

    val isExpanded = windowSizeClass.widthSizeClass != WindowWidthSizeClass.Compact
    val unreadInboxCount = remember(state.inbox) { state.inbox.count { !it.locallyDismissedWhileOffline } }

    fun selectTab(tab: RootTab) {
        if (activeTab == tab) {
            when (tab) {
                RootTab.INBOX -> setSelectedRequest(null)
                RootTab.AGENTS -> setSelectedAgent(null)
                RootTab.TODOS -> todosPopTick++
                RootTab.HISTORY -> historyPopTick++
                RootTab.MACS -> macsPopTick++
            }
            return
        }
        if (!isExpanded) {
            if (tab != RootTab.INBOX) setSelectedRequest(null)
            if (tab != RootTab.AGENTS) setSelectedAgent(null)
        }
        activeTab = tab
    }

    val canNavigateBack = (!isExpanded && ((activeTab == RootTab.INBOX && selectedRequest != null) ||
        (activeTab == RootTab.AGENTS && selectedAgent != null))) || activeTab != RootTab.INBOX
    BackHandler(enabled = canNavigateBack) {
        when {
            !isExpanded && activeTab == RootTab.INBOX && selectedRequest != null -> setSelectedRequest(null)
            !isExpanded && activeTab == RootTab.AGENTS && selectedAgent != null -> setSelectedAgent(null)
            activeTab != RootTab.INBOX -> activeTab = RootTab.INBOX
        }
    }

    LaunchedEffect(deepLink) {
        when (val target = deepLink) {
            is DeepLinkTarget.Request -> {
                setSelectedAgent(null)
                activeTab = RootTab.INBOX
                setSelectedRequest(RequestKey(target.macId, target.requestId))
                controller.consumeDeepLink()
            }
            is DeepLinkTarget.Agent -> {
                setSelectedRequest(null)
                activeTab = RootTab.AGENTS
                setSelectedAgent(AgentKey(target.macId, target.agentKey))
                controller.consumeDeepLink()
            }
            is DeepLinkTarget.Todo -> {
                setSelectedRequest(null)
                setSelectedAgent(null)
                activeTab = RootTab.TODOS
                pendingTodoId = target.todoId
                pendingTodoMacId = target.macId
                controller.consumeDeepLink()
            }
            is DeepLinkTarget.DeliveryProbe -> {
                setSelectedRequest(null)
                setSelectedAgent(null)
                activeTab = RootTab.MACS
                pendingProbeMacId = target.macId
                controller.consumeDeepLink()
            }
            null -> Unit
        }
    }

    val openMarkEditor: (String, String, String?) -> Unit = remember {
        { macId, agentKey, title -> markEditTarget = MarkEditTarget(macId, agentKey, title) }
    }

    val openRequestFromAnywhere: (RequestKey) -> Unit = remember(setSelectedRequest, setSelectedAgent) {
        { key ->
            setSelectedAgent(null)
            activeTab = RootTab.INBOX
            setSelectedRequest(key)
        }
    }

    val openAgentFromAnywhere: (AgentKey) -> Unit = remember(setSelectedRequest, setSelectedAgent) {
        { key ->
            setSelectedRequest(null)
            activeTab = RootTab.AGENTS
            setSelectedAgent(key)
        }
    }

    val openTodoFromAnywhere: (String?, String) -> Unit = remember(setSelectedRequest, setSelectedAgent) {
        { macId, todoId ->
            setSelectedRequest(null)
            setSelectedAgent(null)
            activeTab = RootTab.TODOS
            pendingTodoId = todoId
            pendingTodoMacId = macId
        }
    }

    val openPairingFromInbox: () -> Unit = remember(setSelectedRequest, setSelectedAgent) {
        {
            setSelectedRequest(null)
            setSelectedAgent(null)
            activeTab = RootTab.MACS
            openPairingOnMacs = true
        }
    }

    val openActionLabel = stringResource(R.string.action_open)
    val haptics = LocalHapticFeedback.current
    LaunchedEffect(controller, openActionLabel) {
        controller.events.collect { event ->
            when (event) {
                is EngineEvent.Error -> {
                    // Note reply rejections are surfaced inline with dedicated localized controls.
                    if (event.reason != "needsWake" && event.reason != "unavailable") {
                        snackbarHostState.showSnackbar(event.reason)
                    }
                }
                is EngineEvent.RequestArrived -> {
                    haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                }
                is EngineEvent.Follow -> {
                    val macName = state.macs[event.macId]?.displayName ?: event.macId
                    val label = event.event.title.ifBlank { event.event.agentKey }
                    val msg = "$macName · $label (${event.event.kind})"
                    val result = snackbarHostState.showSnackbar(
                        message = msg,
                        actionLabel = openActionLabel,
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

    // Keep a single stable slot reference across recompositions so tab roots never recompose
    // merely because the bottom bar lambda was recreated.
    val compactBottomBar: @Composable () -> Unit = remember(controller) {
        {
            CompactBottomBar(
                controller = controller,
                activeTab = activeTab,
                onSelectTab = ::selectTab,
            )
        }
    }

    Scaffold(
        modifier = modifier.fillMaxSize(),
        containerColor = MaterialTheme.colorScheme.background,
        contentWindowInsets = if (isExpanded) {
            ScaffoldDefaults.contentWindowInsets.union(WindowInsets.displayCutout)
        } else {
            WindowInsets.statusBars.union(WindowInsets.displayCutout.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
        },
        snackbarHost = {
            SnackbarHost(snackbarHostState, modifier = if (isExpanded) Modifier else Modifier.navigationBarsPadding())
        },
        bottomBar = {
            if (isExpanded) {
                AwayBottomStrip(
                    controller, state,
                    modifier = Modifier.windowInsetsPadding(WindowInsets.navigationBars.only(WindowInsetsSides.Bottom)),
                )
            }
        },
    ) { innerPadding ->
        Row(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
                .consumeWindowInsets(innerPadding),
        ) {
            if (isExpanded) {
                NavigationRail(
                    containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
                ) {
                    val railColors = NavigationRailItemDefaults.colors(
                        selectedIconColor = MaterialTheme.colorScheme.onPrimaryContainer,
                        selectedTextColor = MaterialTheme.colorScheme.onSurface,
                        indicatorColor = MaterialTheme.colorScheme.primaryContainer,
                        unselectedIconColor = MaterialTheme.colorScheme.onSurfaceVariant,
                        unselectedTextColor = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    RootTab.entries.forEach { tab ->
                        NavigationRailItem(
                            selected = activeTab == tab,
                            colors = railColors,
                            onClick = { selectTab(tab) },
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
                VerticalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f))
            }

            AnimatedContent(
                targetState = activeTab,
                transitionSpec = { AskHumanMotion.tabTransition(reduceMotion) },
                modifier = Modifier.weight(1f).fillMaxHeight(),
                label = "rootTab",
            ) { tab ->
                when (tab) {
                    RootTab.INBOX -> {
                        if (isExpanded) {
                            Row(Modifier.fillMaxSize()) {
                                InboxScreen(
                                    controller = controller,
                                    state = state,
                                    selectedRequest = selectedRequest,
                                    onOpenRequest = setSelectedRequest,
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
                                        active = activeTab == RootTab.INBOX,
                                        onBack = { setSelectedRequest(null) },
                                        onSwitchRequest = setSelectedRequest,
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
                            val inboxStack = remember(selectedRequest) {
                                if (selectedRequest != null) listOf<Any>(INBOX_ROOT_KEY, selectedRequest)
                                else listOf<Any>(INBOX_ROOT_KEY)
                            }
                            PushPopHost(
                                stack = inboxStack,
                                peerDirection = switchDirection,
                                reduceMotion = reduceMotion,
                                modifier = Modifier.fillMaxSize(),
                            ) { route, isActive ->
                                if (route is RequestKey) {
                                    RequestDetailScreen(
                                        controller = controller,
                                        state = state,
                                        requestKey = route,
                                        active = activeTab == RootTab.INBOX && isActive,
                                        onBack = { setSelectedRequest(null) },
                                        onSwitchRequest = setSelectedRequest,
                                        onOpenAgent = openAgentFromAnywhere,
                                        onOpenTodo = { todoId -> openTodoFromAnywhere(route.macId, todoId) },
                                        onEditSessionMark = openMarkEditor,
                                    )
                                } else {
                                    TabRoot(compactBottomBar) {
                                        rootState.SaveableStateProvider("inbox") {
                                            InboxScreen(
                                                controller = controller,
                                                state = state,
                                                selectedRequest = null,
                                                onOpenRequest = setSelectedRequest,
                                                onOpenPairing = openPairingFromInbox,
                                                onOpenAgent = openAgentFromAnywhere,
                                                onEditSessionMark = openMarkEditor,
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }

                    RootTab.AGENTS -> {
                        if (isExpanded) {
                            Row(Modifier.fillMaxSize()) {
                                Box(Modifier.weight(0.42f).fillMaxHeight()) {
                                    rootState.SaveableStateProvider("agents") {
                                        AgentsScreen(
                                            controller = controller,
                                            state = state,
                                            selectedAgent = selectedAgent,
                                            onSelectAgent = setSelectedAgent,
                                            onOpenRequest = openRequestFromAnywhere,
                                            onEditSessionMark = openMarkEditor,
                                            modifier = Modifier.fillMaxSize(),
                                        )
                                    }
                                }
                                VerticalDivider()
                                val activeAgent = selectedAgent
                                if (activeAgent != null) {
                                    AgentDetailScreen(
                                        controller = controller,
                                        state = state,
                                        agentKey = activeAgent,
                                        onBack = { setSelectedAgent(null) },
                                        onOpenRequest = openRequestFromAnywhere,
                                        onEditSessionMark = openMarkEditor,
                                        modifier = Modifier.weight(0.58f).fillMaxHeight(),
                                    )
                                } else {
                                    EmptyDetailPlaceholder(
                                        text = stringResource(R.string.agent_detail_select_placeholder),
                                        modifier = Modifier.weight(0.58f).fillMaxHeight(),
                                    )
                                }
                            }
                        } else {
                            val agentsStack = remember(selectedAgent) {
                                if (selectedAgent != null) listOf<Any>(AGENTS_ROOT_KEY, selectedAgent)
                                else listOf<Any>(AGENTS_ROOT_KEY)
                            }
                            PushPopHost(
                                stack = agentsStack,
                                reduceMotion = reduceMotion,
                                modifier = Modifier.fillMaxSize(),
                            ) { route, _ ->
                                if (route is AgentKey) {
                                    AgentDetailScreen(
                                        controller = controller,
                                        state = state,
                                        agentKey = route,
                                        onBack = { setSelectedAgent(null) },
                                        onOpenRequest = openRequestFromAnywhere,
                                        onEditSessionMark = openMarkEditor,
                                    )
                                } else {
                                    TabRoot(compactBottomBar) {
                                        rootState.SaveableStateProvider("agents") {
                                            AgentsScreen(
                                                controller = controller,
                                                state = state,
                                                selectedAgent = null,
                                                onSelectAgent = setSelectedAgent,
                                                onOpenRequest = openRequestFromAnywhere,
                                                onEditSessionMark = openMarkEditor,
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }

                    RootTab.TODOS -> TodosScreen(
                        controller = controller,
                        state = state,
                        initialTodoId = pendingTodoId,
                        initialTodoMacId = pendingTodoMacId,
                        onConsumedInitialTodo = {
                            pendingTodoId = null
                            pendingTodoMacId = null
                        },
                        isExpanded = isExpanded,
                        popToRootTick = todosPopTick,
                        compactBottomBar = if (isExpanded) null else compactBottomBar,
                    )

                    RootTab.HISTORY -> HistoryScreen(
                        controller = controller,
                        state = state,
                        onOpenAgent = openAgentFromAnywhere,
                        onEditSessionMark = openMarkEditor,
                        isExpanded = isExpanded,
                        popToRootTick = historyPopTick,
                        compactBottomBar = if (isExpanded) null else compactBottomBar,
                    )

                    RootTab.MACS -> MacsSettingsScreen(
                        controller = controller,
                        state = state,
                        initialOpenPairing = openPairingOnMacs,
                        onConsumedOpenPairing = { openPairingOnMacs = false },
                        initialProbeMacId = pendingProbeMacId,
                        onConsumedProbeMacId = { pendingProbeMacId = null },
                        popToRootTick = macsPopTick,
                        compactBottomBar = if (isExpanded) null else compactBottomBar,
                    )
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
    Box(
        modifier = modifier.fillMaxSize().background(MaterialTheme.colorScheme.background).padding(24.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = text,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}
