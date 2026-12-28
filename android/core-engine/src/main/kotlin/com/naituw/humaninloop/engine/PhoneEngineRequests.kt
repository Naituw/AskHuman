package com.naituw.humaninloop.engine

import com.naituw.humaninloop.markdown.PreviewLine
import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.*

internal fun PhoneEngine.loadLocal() {
    if (localLoaded) return
    for (item in store.cachedRequests()) {
        if (item.macId !in current.macs) continue
        val key = RequestKey(item.macId, item.requestId)
        requests[key] = item
        if (store.draft(item.macId, item.requestId) != null) drafts.add(key)
    }
    current = current.copy(
        history = store.history(), titleTimelines = store.titleTimelines(),
        outbox = store.outboxItems().filter { it.macId in current.macs },
    )
    refreshInbox()
    localLoaded = true
}

internal fun PhoneEngine.cache(item: CachedRequest) {
    val key = RequestKey(item.macId, item.requestId)
    if (requests.put(key, item) != item) store.saveRequest(item)
}

internal fun PhoneEngine.refreshInbox() {
    val items = requests.map { (key, item) ->
        InboxItem(item.macId, item.summary, item.view, item.unread, key in drafts, item.removedForNow)
    }.sortedByDescending { it.summary.createdAt }
    val counts = items.filterNot { it.locallyDismissedWhileOffline }.groupingBy { it.macId }.eachCount()
    current = current.copy(inbox = items, macs = current.macs.mapValues { (id, mac) -> mac.copy(pendingCount = counts[id] ?: 0) })
}

internal fun PhoneEngine.exitRequest() {
    historyReads.clear()
    current = current.copy(activeRequest = null, sessionHistory = emptyMap())
}

internal suspend fun PhoneEngine.seeRequest(key: RequestKey, open: Boolean = false) {
    val item = requests[key] ?: return
    if (item.unread) {
        cache(item.copy(unread = false))
        refreshInbox()
    }
    val (mac, id) = key
    if (id in store.displayedRequestIds(mac)) {
        emitTrayChange(EngineEvent.NotificationCancelled(mac, id)) { store.setDisplayed(mac, id, false) }
    }
    if (open && (item.view == null || item.view?.ask?.isNote == true)) send(mac, RequestGet(id))
    val peer = sessions[mac] ?: return
    if (id !in peer.seen && send(mac, RequestSeen(id)) != null) peer.seen.add(id)
}

private suspend fun PhoneEngine.hydrate(mac: String, summary: RequestSummary, inline: RequestView?, peer: PeerSession) {
    val id = summary.id
    val old = requests[RequestKey(mac, id)]
    val view = (inline ?: old?.view?.takeIf { old.model == 3 })
        ?.takeIf { it.kind == summary.kind && it.contentHash == summary.contentHash }
    if (old?.view?.contentHash != view?.contentHash) peer.acknowledged.remove(id)
    var item = CachedRequest(mac, summary, view, old?.receivedAtMs ?: nowMs(), unread = old == null || old.unread || old.removedForNow)
    if (view == null) {
        if (current.foreground) send(mac, RequestGet(id))
    } else {
        if (id !in peer.acknowledged && send(mac, RequestAck(id)) != null) peer.acknowledged.add(id)
        item = item.copy(acked = id in peer.acknowledged)
        if (!item.unread && id !in peer.seen && send(mac, RequestSeen(id)) != null) peer.seen.add(id)
    }
    cache(item)
}

private fun RequestView.summary() = RequestSummary(
    id, kind, project, agent, createdAt,
    PreviewLine.make(ask?.message?.text?.ifBlank { ask?.questions?.firstOrNull()?.text.orEmpty() } ?: confirm?.title.orEmpty()),
    contentHash, 0u, sessionTitle, escalated, popupKind, noteAlert,
)

private fun WireMessage.requestIds(): List<String> = when (this) {
    is AnswerSubmit -> listOf(requestId)
    is ConfirmDecide -> listOf(requestId)
    is NoteAckBatch -> requestIds
    else -> emptyList()
}

private fun PhoneEngine.hasPendingSubmission(mac: String, id: String) =
    current.outbox.any { it.macId == mac && it.failure == null && id in it.message().requestIds() }

private fun PhoneEngine.discardFailures(mac: String, id: String) {
    for (item in current.outbox) {
        if (item.macId == mac && item.failure != null && id in item.message().requestIds()) {
            removeSubmission(item.clientMsgId)
        }
    }
}

// A journal ACK may still identify our own answer. Keep the remote outcome until that ACK arrives.
private suspend fun PhoneEngine.resolve(mac: String, peer: PeerSession, id: String, result: ResolvedOutcome?) {
    if (hasPendingSubmission(mac, id)) {
        val previous = peer.deferredResolutions.put(id, result)
        if (previous == null && result != null) cancelNotification(mac, id)
    } else {
        finish(RequestKey(mac, id), outcome(result?.how), result?.by, at = result?.resolvedAtMs ?: nowMs(),
            authoritative = result != null)
    }
}

private suspend fun PhoneEngine.refreshAfterSubmission(mac: String, ids: List<String>) {
    val peer = sessions[mac]
    if (peer != null) {
        for (id in ids) if (id in peer.deferredResolutions) resolve(mac, peer, id, peer.deferredResolutions[id])
    }
    refreshInbox()
}

private suspend fun PhoneEngine.snapshot(mac: String, peer: PeerSession, snapshot: InboxSnapshot) {
    if (current.macs[mac]?.epoch != snapshot.epoch || (peer.inboxRev ?: 0uL) > snapshot.rev) return
    peer.inboxRev = snapshot.rev
    updateMac(mac) { it.copy(fullSynced = true) }
    store.saveMeta(mac, store.meta(mac).copy(lastSyncedAtMs = nowMs()))
    val ids = snapshot.items.mapTo(mutableSetOf()) { it.id }
    peer.deferredResolutions.keys.removeAll(ids)
    val outcomes = snapshot.resolvedOutcomes.associateBy { it.id }
    val missing = requests.keys.filter { it.macId == mac && it.requestId !in ids }
    for (key in missing) {
        val id = key.requestId
        resolve(mac, peer, id, outcomes[id] ?: peer.deferredResolutions[id])
    }
    val views = snapshot.inlineViews.associateBy { it.id }
    for (item in snapshot.items) hydrate(mac, item, views[item.id], peer)
    refreshInbox()
    emitTrayChange(EngineEvent.InboxSynced(mac, ids)) {
        val displayed = store.displayedRequestIds(mac)
        for (id in outcomes.keys.intersect(displayed)) store.markResolved(mac, id)
        // A live alert may have overtaken this snapshot. Absence only clears the tray entry.
        for (id in displayed - ids - outcomes.keys) store.setDisplayed(mac, id, false)
    }
    replay(mac)
    maybeAutoConnectDirectAccel(mac)
}

internal suspend fun PhoneEngine.requestMessage(mac: String, peer: PeerSession, message: WireMessage) {
    when (message) {
        is InboxSnapshot -> snapshot(mac, peer, message)
        is RequestNew, is RequestResolved -> {
            val rev = if (message is RequestNew) message.rev else (message as RequestResolved).rev
            val last = peer.inboxRev
            if (last != null && rev <= last) return
            if (last == null || rev != last + 1u) {
                if (current.foreground) send(mac, Resync("inbox"))
                return
            }
            peer.inboxRev = rev
            if (message is RequestNew) {
                val view = message.request
                peer.deferredResolutions.remove(view.id)
                val new = RequestKey(mac, view.id) !in requests
                hydrate(mac, view.summary(), view.takeIf { message.full }, peer)
                if (new) emit(EngineEvent.RequestArrived(mac, view.id))
            } else if (message is RequestResolved) {
                resolve(mac, peer, message.requestId, ResolvedOutcome(message.requestId, message.how, nowMs(), by = message.by))
            }
            refreshInbox()
        }
        is RequestFull -> {
            val view = message.request
            val old = requests[RequestKey(mac, view.id)] ?: return
            if (old.summary.contentHash != view.contentHash) return
            hydrate(mac, old.summary, view, peer)
            refreshInbox()
        }
        is AnswerAck -> settle(mac, message.clientMsgId, listOf(NoteAckBatchItem(message.requestId, message.status, message.reason)))
        is ConfirmAck -> settle(mac, message.clientMsgId, listOf(NoteAckBatchItem(message.requestId, message.status, message.reason)))
        is NoteAckBatchAck -> {
            if (current.outbox.none { it.macId == mac && it.type == WireType.NOTE_ACK_BATCH && it.clientMsgId == message.clientMsgId }) return
            settle(mac, message.clientMsgId, message.results)
            val rev = message.rev ?: return
            val last = peer.inboxRev ?: return
            if (rev <= last) return
            val accepted = message.results.count { it.status == "accepted" }
            if (rev == last + accepted.toULong()) peer.inboxRev = rev else send(mac, Resync("inbox"))
        }
        else -> Unit
    }
}

private fun outcome(how: String?) = when (how) {
    "answered" -> HistoryOutcome.ANSWERED
    "answeredElsewhere", "lost" -> HistoryOutcome.ANSWERED_ELSEWHERE
    "expired" -> HistoryOutcome.EXPIRED
    "cancelled" -> HistoryOutcome.CANCELLED
    "dismissed" -> HistoryOutcome.DISMISSED
    else -> HistoryOutcome.ENDED
}

private suspend fun PhoneEngine.cancelNotification(mac: String, id: String) {
    emitTrayChange(EngineEvent.NotificationCancelled(mac, id)) { store.markResolved(mac, id) }
}

private suspend fun PhoneEngine.finish(
    key: RequestKey, result: HistoryOutcome, by: String? = null, submitted: WireMessage? = null, at: Long = nowMs(),
    authoritative: Boolean = true,
) {
    val (mac, id) = key
    discardFailures(mac, id)
    if (sessions[mac]?.deferredResolutions?.remove(id) == null && authoritative) cancelNotification(mac, id)
    val cached = requests.remove(key) ?: return
    val view = cached.view ?: with(cached.summary) {
        RequestView(id, kind, createdAt, agent, project, "", contentHash, sessionTitle = sessionTitle, truncated = true)
    }
    val answer = submitted as? AnswerSubmit
    val confirm = submitted as? ConfirmDecide
    val entry = HistoryEntry(
        mac, current.macs.getValue(mac).displayName, view, result, at, cached.receivedAtMs,
        by = by, answers = if (submitted is NoteAckBatch) listOf(AnswerItem(0, listOf(0))) else answer?.answers.orEmpty(),
        annotations = answer?.annotations.orEmpty(),
        attachmentAnnotations = answer?.attachmentAnnotations.orEmpty(), confirmInput = confirm?.input,
        confirmChoice = view.confirm?.choices?.find { it.wireIndex == confirm?.wireIndex }?.label,
    )
    store.appendHistory(entry)
    store.removeRequest(mac, id)
    store.removeDraft(mac, id)
    drafts.remove(key)
    val finishedUploads = current.uploads.filterValues { it.macId == mac && it.begin.scope.requestId == id }.keys
    uploadBytes.keys.removeAll(finishedUploads)
    sessions[mac]?.uploadsStarted?.removeAll(finishedUploads)
    current = current.copy(uploads = current.uploads - finishedUploads)
    if (current.activeRequest == key) exitRequest()
    current = current.copy(history = store.history())
    emit(EngineEvent.RequestFinished(entry))
}

private fun PhoneEngine.saveSubmission(item: OutboxItem) {
    store.saveOutbox(item)
    current = current.copy(outbox = current.outbox.filterNot { it.clientMsgId == item.clientMsgId } + item)
}

internal fun PhoneEngine.removeSubmission(id: String) {
    store.removeOutbox(id)
    current = current.copy(outbox = current.outbox.filterNot { it.clientMsgId == id })
}

internal suspend fun PhoneEngine.discardOutboxItem(id: String) {
    val item = current.outbox.find { it.clientMsgId == id } ?: return
    removeSubmission(id)
    refreshAfterSubmission(item.macId, item.message().requestIds())
}

internal suspend fun PhoneEngine.enqueue(mac: String, message: WireMessage) {
    val peer = current.macs.getValue(mac)
    val files = when (message) {
        is AnswerSubmit -> message.answers.flatMap { it.files + it.images }
        is TaskCreate -> message.files.orEmpty()
        else -> emptyList()
    }
    for (id in files) current.uploads[id]?.let { check(it.macId == mac && it.complete) { "Upload not ready" } }
    when (message) {
        is TaskCreate -> {
            check(peer.caps.newTask)
            taskOwners[message.clientMsgId] = mac
            current = current.copy(tasks = current.tasks + (message.clientMsgId to TaskStatus(message.clientMsgId, "sending")))
        }
        is SessionEdit -> check(peer.caps.sessionMarks)
        else -> {
            for (id in message.requestIds()) {
                val item = requests.getValue(RequestKey(mac, id))
                check(if (message is ConfirmDecide) item.view?.confirm != null else item.view?.ask != null)
                check(!hasPendingSubmission(mac, id)) { "Submission already pending" }
            }
            for (id in message.requestIds()) discardFailures(mac, id)
        }
    }
    val item = OutboxItem(mac, message, nowMs())
    saveSubmission(item)
    transmit(item)
}

internal suspend fun PhoneEngine.retry(item: OutboxItem) {
    val pending = item.copy(failure = null)
    saveSubmission(pending)
    sessions[item.macId]?.sent?.remove(item.clientMsgId)
    transmit(pending)
}

private suspend fun PhoneEngine.transmit(item: OutboxItem) {
    val mac = current.macs[item.macId] ?: return
    if (!current.foreground || !mac.fullSynced) return
    val message = item.message()
    if (message is NoteAckBatch && !mac.caps.batchNoteAck) {
        for (id in message.requestIds) {
            val single = AnswerSubmit("${item.clientMsgId}:$id", id, "send", listOf(AnswerItem(0, listOf(0))))
            val replacement = OutboxItem(item.macId, single, item.createdAtMs)
            saveSubmission(replacement)
            transmit(replacement)
        }
        removeSubmission(item.clientMsgId)
        return
    }
    try {
        if (send(item.macId, message) == null) return
    } catch (_: IllegalArgumentException) {
        val reason = "Submission cannot fit in a wire message"
        saveSubmission(item.copy(failure = reason))
        refreshAfterSubmission(item.macId, message.requestIds())
        emit(EngineEvent.Error(reason, item.macId))
        return
    }
    sessions[item.macId]?.sent?.add(item.clientMsgId)
    saveSubmission(item.copy(attempts = item.attempts + 1))
}

internal suspend fun PhoneEngine.replay(id: String) {
    if (!current.foreground || current.macs[id]?.fullSynced != true) return
    val peer = sessions[id] ?: return
    resumeUploads(id)
    for (item in current.outbox) {
        if (item.macId == id && item.failure == null && item.clientMsgId !in peer.sent) transmit(item)
    }
}

private suspend fun PhoneEngine.settle(mac: String, clientId: String, results: List<NoteAckBatchItem>) {
    val item = current.outbox.find { it.macId == mac && it.clientMsgId == clientId } ?: return
    val body = item.message()
    val ids = body.requestIds()
    if (ids.isEmpty()) return
    val byId = results.associateBy { it.requestId }
    if (body !is NoteAckBatch && ids.single() !in byId) return
    val cancelled = (body as? AnswerSubmit)?.action == "cancel" || (body as? ConfirmDecide)?.dismiss == true
    var failure: String? = null
    for (id in ids) {
        val result = byId[id] ?: NoteAckBatchItem(id, "invalid")
        val key = RequestKey(mac, id)
        when (result.status) {
            "accepted" -> finish(key, if (cancelled) HistoryOutcome.CANCELLED else HistoryOutcome.ANSWERED, submitted = body)
            "lost", "expired" -> finish(key, outcome(result.status))
            else -> {
                val reason = result.reason ?: result.status
                if (body is NoteAckBatch) {
                    val single = AnswerSubmit("$clientId:$id", id, "send", listOf(AnswerItem(0, listOf(0))))
                    saveSubmission(OutboxItem(mac, single, nowMs()).copy(failure = reason))
                    emit(EngineEvent.Error(reason, mac))
                } else failure = reason
            }
        }
    }
    if (failure == null) removeSubmission(clientId) else {
        saveSubmission(item.copy(failure = failure))
        emit(EngineEvent.Error(failure, mac))
    }
    refreshAfterSubmission(mac, ids)
}
