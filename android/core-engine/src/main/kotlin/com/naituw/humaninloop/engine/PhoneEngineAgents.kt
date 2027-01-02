package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.*
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

internal suspend fun PhoneEngine.agentCommand(mac: String, message: WireMessage) {
    val peer = current.macs.getValue(mac)
    val caps = peer.caps
    when (message) {
        is WatchOpen -> {
            val key = AgentKey(mac, message.agentKey)
            if (current.watches[key]?.active == true) return
            check(caps.watch && (key in current.watches || current.watches.size < MAX_LIVE_WATCH_PER_PHONE)) {
                "Watch unavailable or limit reached"
            }
            val active = current.foreground && peer.online && !peer.syncDeferred && send(mac, message) != null
            current = current.copy(watches = current.watches + (key to WatchState(active)))
            return
        }
        is WatchClose -> {
            val key = AgentKey(mac, message.agentKey)
            sessions[mac]?.watchText?.remove(message.agentKey)
            if (current.watches[key]?.active == true) send(mac, message)
            current = current.copy(watches = current.watches - key)
            return
        }
        is FollowSet -> {
            val old = current.follows[mac].orEmpty()
            val keys = if (message.on) old + message.agentKey else old - message.agentKey
            check(keys.size <= MAX_FOLLOW) { "Follow limit reached" }
            check(send(mac, message) != null) { COMPUTER_OFFLINE }
            current = current.copy(follows = current.follows + (mac to keys))
            return
        }
        is InterjectClear, is InterjectQuery, is InterjectSend -> check(caps.interject)
        is TaskOptionsGet, is TaskTodosGet -> check(caps.newTask)
        is TaskSkillsGet -> check(caps.taskSkills)
        is AwaySet, is AwaySessionSet -> check(caps.away)
        else -> Unit
    }
    check(send(mac, message) != null) { COMPUTER_OFFLINE }
}

internal suspend fun PhoneEngine.suspendViews() {
    for ((key, state) in current.watches) if (state.active) send(key.macId, WatchClose(key.agentKey))
    sessions.values.forEach { it.watchText.clear() }
    current = current.copy(watches = current.watches.mapValues { WatchState() })
    watchingTodos?.let { send(it, TodoWatch(false)) }
    watchingTodos = null
}

internal suspend fun PhoneEngine.resumeViews(id: String) {
    val mac = current.macs.getValue(id)
    if (mac.caps.watch) {
        for (key in current.watches.keys.filter { it.macId == id }) agentCommand(id, WatchOpen(key.agentKey))
    }
    if (todosRequested) discoverTodos(id)
    routeTodos()
    if (mac.fullSynced) {
        for (item in current.inbox) {
            if (item.macId == id && item.view == null) send(id, RequestGet(item.requestId))
        }
        replay(id)
    }
}

private suspend fun PhoneEngine.expandWatchFrame(id: String, peer: PeerSession, message: WatchFrame): WatchFrame {
    val body = message.frame as? JsonObject ?: return message
    val latest = body["latestText"] as? JsonObject ?: return message
    val key = message.agentKey
    if (latest["same"] != JsonPrimitive(true)) {
        peer.watchText[key] = latest
        return message
    }
    val held = peer.watchText[key]
    if (held != null && held["kind"] == latest["kind"] && held["revision"] == latest["revision"]) {
        return message.copy(frame = JsonObject(body + ("latestText" to held)))
    }
    // A fresh open asks the gateway to include the missing words in full.
    send(id, WatchOpen(key))
    return message.copy(frame = JsonObject(body - "latestText"))
}

internal suspend fun PhoneEngine.agentMessage(id: String, peer: PeerSession, message: WireMessage) {
    val mac = current.macs.getValue(id)
    when (message) {
        is SlotState -> {
            if (peer.slotRev?.let { it >= message.rev } == true) return
            peer.slotRev = message.rev
            updateMac(id) { it.copy(slot = SlotInfo(message.active, message.autoActivation)) }
        }
        is AwayState -> if (mac.away?.let { it.rev >= message.rev } != true) updateMac(id) { it.copy(away = message) }
        is MarksState -> {
            if (!mac.caps.sessionMarks || mac.marksRev?.let { it >= message.rev } == true) return
            updateMac(id) { it.copy(marksRev = message.rev, marks = message.marks.associateBy { mark -> mark.key }) }
            store.saveMeta(id, store.meta(id).copy(marksSnapshot = message.marks, marksRev = message.rev))
        }
        is AgentsSnapshot -> {
            if (message.epoch != mac.epoch || peer.agentsRev?.let { it > message.rev } == true) return
            peer.agentsRev = message.rev
            val updated = message.agents.associateBy { it.key }
            current = current.copy(agents = current.agents + (id to updated))
            reopenRevivedWatches(id, mac, updated)
        }
        is AgentsDelta -> {
            val last = peer.agentsRev
            if (last != null && message.rev <= last) return
            if (last == null || last + 1u != message.rev) {
                if (current.foreground) send(id, Resync("agents"))
                return
            }
            peer.agentsRev = message.rev
            val upserted = message.upsert.associateBy { it.key }
            val agents = current.agents[id].orEmpty() - message.remove.toSet() + upserted
            current = current.copy(agents = current.agents + (id to agents))
            reopenRevivedWatches(id, mac, upserted)
        }
        is FollowState -> {
            if (peer.followRev?.let { it > message.rev } == true) return
            peer.followRev = message.rev
            val keys = message.keys.take(MAX_FOLLOW)
            current = current.copy(follows = current.follows + (id to keys.toSet()))
            store.saveMeta(id, store.meta(id).copy(follow = keys))
            message.error?.let { emit(EngineEvent.Error(it, id)) }
        }
        is FollowEvent -> emit(EngineEvent.Follow(id, message))
        is WatchFrame -> {
            val key = AgentKey(id, message.agentKey)
            val watch = current.watches[key] ?: return
            if (!watch.active || watch.frame?.let { it.seq >= message.seq } == true) return
            val expanded = expandWatchFrame(id, peer, message)
            current = current.copy(watches = current.watches + (key to watch.copy(frame = expanded)))
        }
        is WatchClosed -> {
            val key = AgentKey(id, message.agentKey)
            val watch = current.watches[key] ?: return
            current = current.copy(watches = current.watches + (key to watch.copy(active = false, reason = message.reason)))
        }
        is InterjectAck -> {
            val key = AgentKey(id, message.agentKey)
            val state = InterjectState(message.agentKey, message.pending, clientMsgId = message.clientMsgId)
            current = current.copy(interjects = current.interjects + (key to state))
            emit(EngineEvent.InterjectResult(id, message))
        }
        is InterjectState -> current = current.copy(interjects = current.interjects + (AgentKey(id, message.agentKey) to message))
        is InterjectConsumed -> {
            current = current.copy(interjects = current.interjects - AgentKey(id, message.agentKey))
            emit(EngineEvent.InterjectConsumed(id, message.agentKey))
        }
        is TaskOptions -> current = current.copy(taskOptions = current.taskOptions + (id to message))
        is TaskSkills -> current = current.copy(taskSkills = current.taskSkills + (id to message))
        is TaskTodos -> current = current.copy(taskTodos = current.taskTodos + (id to message))
        is TaskStatus -> {
            val client = message.clientMsgId
            if (taskOwners[client] != id && current.outbox.none { it.macId == id && it.clientMsgId == client && it.type == WireType.TASK_CREATE }) return
            taskOwners[client] = id
            removeSubmission(client)
            current = current.copy(tasks = current.tasks + (client to message))
        }
        is SessionEditResult -> {
            if (current.outbox.none { it.macId == id && it.clientMsgId == message.clientMsgId && it.type == WireType.SESSION_EDIT }) return
            removeSubmission(message.clientMsgId)
            emit(EngineEvent.SessionEdited(id, message))
        }
        else -> Unit
    }
}

private suspend fun PhoneEngine.reopenRevivedWatches(
    id: String,
    mac: MacRuntimeState,
    updated: Map<String, AgentView>,
) {
    if (!current.foreground || !mac.online || !mac.caps.watch || mac.syncDeferred) return
    var watches = current.watches
    for (view in updated.values) {
        if (view.state == "ended") continue
        val key = AgentKey(id, view.key)
        val watch = watches[key] ?: continue
        if (watch.active || watch.reason != "ended") continue
        // Drop cached incremental text and prior frame seq so the gateway's fresh seq=1 stream is accepted.
        sessions[id]?.watchText?.remove(view.key)
        if (send(id, WatchOpen(view.key)) != null) {
            watches = watches + (key to WatchState(active = true))
        }
    }
    if (watches !== current.watches) {
        current = current.copy(watches = watches)
    }
}
