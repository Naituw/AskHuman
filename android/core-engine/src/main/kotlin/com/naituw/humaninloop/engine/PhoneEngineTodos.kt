package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.*

private fun PhoneEngine.canServeTodos(id: String): Boolean {
    val mac = current.macs[id] ?: return false
    return mac.online && !mac.syncDeferred && mac.caps.todos
}

internal suspend fun PhoneEngine.discoverTodos(id: String, refresh: Boolean = false) {
    val peer = sessions[id] ?: return
    if (!canServeTodos(id) || !current.foreground) return
    if (refresh || !peer.discoveredTodos) send(id, TodoProjectsGet)
}

internal suspend fun PhoneEngine.requestTodos() {
    todosRequested = true
    when (val source = current.todoSource) {
        is TodoSource.Mac -> discoverTodos(source.macId, refresh = true)
        TodoSource.ICloud -> current.macs.keys.forEach { discoverTodos(it, refresh = true) }
    }
    routeTodos()
}

/** Keep a healthy proxy. A reconnect must rediscover its sync mode before it may proxy writes. */
internal suspend fun PhoneEngine.routeTodos() {
    if (!todosRequested) return
    val cloud = TodoSource.ICloud
    val old = current.todos[cloud]?.proxyMacId
    val candidates = current.macs.keys.filter { id ->
        val projects = current.todos[TodoSource.Mac(id)]?.projects
        canServeTodos(id) && sessions[id]?.discoveredTodos == true &&
            projects?.mode == "icloud" && projects.sync?.paused == null
    }
    val chosen = old?.takeIf { it in candidates } ?: candidates.firstOrNull()
    val sources = current.todos.toMutableMap()
    for (id in current.macs.keys) {
        val key = TodoSource.Mac(id)
        sources[key] = (sources[key] ?: TodoState()).copy(proxyMacId = id.takeIf { canServeTodos(it) })
    }
    sources[cloud] = chosen?.let { sources[TodoSource.Mac(it)] } ?: TodoState()
    current = current.copy(todos = sources)
    if (!current.foreground) return
    val next = current.selectedTodos.proxyMacId
    if (next != watchingTodos) {
        watchingTodos?.let { send(it, TodoWatch(false)) }
        watchingTodos = next
        if (next != null) send(next, TodoWatch(true))
    }
}

internal suspend fun PhoneEngine.todoMessage(id: String, message: WireMessage) {
    val key = TodoSource.Mac(id)
    val previous = current.todos[key] ?: TodoState()
    val state = when (message) {
        is TodoProjects -> {
            // The revision is a file signature (mtime XOR length), not a sequence number.
            sessions.getValue(id).discoveredTodos = true
            previous.copy(projects = message)
        }
        is ProjectTodos -> previous.copy(lists = previous.lists + (message.id to message))
        is TodoDetail -> previous.copy(details = previous.details + (message.todoId to message))
        is TodoAck -> {
            emit(EngineEvent.TodoResult(id, message))
            previous.copy(lastAck = message, lists = message.list?.let { previous.lists + (it.id to it) } ?: previous.lists)
        }
        is TodoChanged -> {
            if (id == watchingTodos && current.foreground) {
                discoverTodos(id, refresh = true)
                previous.lists.keys.forEach { send(id, TodoListGet(it)) }
                previous.details.keys.forEach { send(id, TodoGet(it)) }
            }
            return
        }
        else -> return
    }
    current = current.copy(todos = current.todos + (key to state))
    routeTodos()
}

internal data class HistoryRead(val key: AgentKey, val titlesOnly: Boolean, val append: Boolean)

internal suspend fun PhoneEngine.readHistory(key: AgentKey, beforeId: String?, titlesOnly: Boolean) {
    val caps = current.macs.getValue(key.macId).caps
    check(caps.sessionHistory)
    val cursor = beforeId?.let { id ->
        current.sessionHistory[key].orEmpty().firstNotNullOfOrNull { page -> page.items.find { it.id == id }?.at }
    }
    val active = current.activeRequest?.let { requests[it] }?.takeIf { it.macId == key.macId && it.view?.agentKey == key.agentKey }
    val get = SessionHistoryGet(
        randomMsgId(), key.agentKey, cursor ?: active?.summary?.createdAt ?: nowMs(), if (titlesOnly) 1 else SESSION_HISTORY_PAGE,
        beforeId = beforeId, pictures = !titlesOnly && caps.historyPictures, inlineAssets = !titlesOnly && caps.inlineAssets,
        refs = !titlesOnly && caps.messageRefs, agentRefs = !titlesOnly && caps.agentRefs,
    )
    check(send(key.macId, get) != null) { COMPUTER_OFFLINE }
    historyReads[get.reqId] = HistoryRead(key, titlesOnly, beforeId != null)
}

internal fun PhoneEngine.receiveHistory(id: String, page: SessionHistory) {
    val read = historyReads[page.reqId] ?: return
    if (read.key != AgentKey(id, page.agentKey)) return
    historyReads.remove(page.reqId)
    if (page.titleHistory.isNotEmpty() && store.saveTitleTimeline(id, page.agentKey, page.titleHistory)) {
        current = current.copy(titleTimelines = store.titleTimelines())
    }
    if (read.titlesOnly) return
    val pages = if (read.append) current.sessionHistory[read.key].orEmpty() + page else listOf(page)
    current = current.copy(sessionHistory = current.sessionHistory + (read.key to pages))
}
