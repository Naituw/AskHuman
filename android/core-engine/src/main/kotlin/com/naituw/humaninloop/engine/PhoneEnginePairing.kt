package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.*
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import java.io.IOException

internal class PairAttempt(val code: PairCode, phoneId: String) {
    val broker = BrokerConfig(code.broker)
    val topic = topicPair(code.username, code.ticketId)
    private val secret = decodeBase64Url(code.ticketSecret)
    private val publicKey = decodeBase64Url(code.macPubKey)
    private val phone = X25519KeyPair()
    val ek = encodeBase64Url(phone.publicKey)
    val ticket = ticketKey(secret, code.ticketId)
    val keys = derivePairKeys(
        phone.sharedSecret(publicKey), secret, code.macId, phoneId, code.ticketId, publicKey, phone.publicKey,
    )
}

internal fun PhoneEngine.restoredMac(secret: PairedMacSecret): MacRuntimeState {
    val meta = store.meta(secret.macId)
    val push = restoredPushState(secret.macId)
    return MacRuntimeState(
        secret.macId, meta.macName.ifBlank { secret.macName }, meta.aliasName,
        meta.iconOverride ?: meta.macIcon ?: secret.macIcon, epoch = meta.lastEpoch,
        caps = capabilities.available(meta.cachedCaps ?: Caps(false, false, false)), lastSeenAtMs = meta.lastSeenAtMs,
        pushState = push, probeStatus = if (push?.verified == true) "verified" else null,
        marks = meta.marksSnapshot.takeIf { capabilities.sessionMarks }.orEmpty().associateBy { it.key }, marksRev = meta.marksRev,
    )
}

internal suspend fun PhoneEngine.beginPairing(raw: String) {
    if (pairing != null) endPairing(null)
    val attempt = try {
        PairAttempt(PairCode.decode(raw, nowMs() / 1000), vault.phoneId)
    } catch (_: IllegalArgumentException) {
        current = current.copy(pairing = PairingSession(PairingStage.FAILED, reason = "Invalid or expired pairing code"))
        return
    }
    val code = attempt.code
    if (current.macs.isNotEmpty() && vault.broker?.sameAccount(attempt.broker) != true) {
        current = current.copy(pairing = PairingSession(PairingStage.FAILED, reason = "Different broker account"))
        return
    }
    if (mqtt != null && vault.broker?.password != attempt.broker.password) disconnect()
    pairing = attempt
    current = current.copy(pairing = PairingSession(PairingStage.WAITING, code.macId, code.macName, expiresAtSec = code.expiresAt))
    pairingTimer = scope.launch {
        delay(code.expiresAt * 1000 - nowMs())
        post { if (pairing === attempt) endPairing("Pairing code expired") }
    }
    backoff.onConfigChanged()
    if (current.connection is ConnectionState.Error) current = current.copy(connection = ConnectionState.Disconnected)
    changeForeground(true)
    if (current.connection is ConnectionState.Connected) {
        if (subscribeOrReconnect(listOf(attempt.topic))) sendPairRequest(attempt)
    } else connectIfNeeded()
}

internal suspend fun PhoneEngine.sendPairRequest(attempt: PairAttempt) {
    val request = PairRequest(vault.phoneId, phoneName, attempt.ek, appVersion, platform = "android")
    val payload = sealMessage(attempt.ticket, attempt.topic, vault.phoneId, KID_TICKET, WireCodec.plain(request, nowMs()))
    if (mqtt?.publish(attempt.topic, payload) == null) return endPairing("Pairing request failed")
    current = current.copy(pairing = current.pairing?.copy(stage = PairingStage.SAS, sasCode = sasCode(attempt.keys.sas)))
}

internal suspend fun PhoneEngine.receivePair(
    attempt: PairAttempt, topic: String, frame: EnvelopeFrame, down: Boolean,
): Boolean {
    val key = when {
        topic == attempt.topic && frame.kid == KID_TICKET -> attempt.ticket
        down && frame.kid == KID_PAIR -> attempt.keys.m2p
        else -> return false
    }
    val message = try {
        val plain = openMessage(key, topic, frame).head
        if (plain.ts !in nowMs() - CLOCK_SKEW_MS..nowMs() + CLOCK_SKEW_MS) return true
        WireCodec.decode(plain)
    } catch (_: IllegalArgumentException) { return false }
    when {
        !down && message is PairPending && message.macId == frame.sender ->
            current = current.copy(pairing = current.pairing?.copy(stage = PairingStage.CONFIRMING))
        !down && message is PairReject -> endPairing(message.reason)
        down && message is PairAccept && message.macId == frame.sender -> finishPair(attempt, message)
        else -> return false
    }
    return true
}

private suspend fun PhoneEngine.finishPair(attempt: PairAttempt, accept: PairAccept) {
    val id = accept.macId
    val secret = PairedMacSecret(
        id, accept.macName.ifBlank { attempt.code.macName }, DeviceIcon.normalize(accept.macIcon)?.id,
        m2p = attempt.keys.m2p, p2m = attempt.keys.p2m, pairedAtMs = nowMs(),
    )
    val previous = vault.pairing(id)
    val topic = topicUp(attempt.broker.username, id)
    // Registration is separate. PairDone cannot express provider, verification or generation.
    val done = sealMessage(secret.p2m, topic, vault.phoneId, KID_PAIR, WireCodec.plain(PairDone(phoneName), nowMs()))
    val acknowledged = try {
        mqtt?.publishAndAwaitAck(topic, done) == true
    } catch (_: IOException) {
        false
    }
    if (!acknowledged) return endPairing("Pairing was not acknowledged")
    vault.savePairing(secret)
    vault.saveBroker(attempt.broker.copy(lastVia = mqtt?.lastSuccessfulVia?.name))
    if (previous != null) {
        vault.pushRegistration(attempt.broker.relayUrl)?.let {
            vault.savePushRegistration(it.copy(verifiedByMac = it.verifiedByMac - id))
        }
    }
    store.saveMeta(id, store.meta(id).copy(
        macName = secret.macName, macIcon = secret.macIcon, cachedCaps = accept.caps, lastSeenAtMs = nowMs(),
    ))
    current = current.copy(macs = current.macs + (id to restoredMac(secret)))
    endPairing(null, success = true)
    hello(id)
    emit(EngineEvent.PairingFinished(id))
}

internal suspend fun PhoneEngine.endPairing(reason: String?, success: Boolean = false) {
    pairingTimer?.cancel()
    pairing?.let { mqtt?.unsubscribe(it.topic) }
    if (pairing != null && current.macs.isEmpty()) disconnect()
    pairing = null
    val result = when {
        success -> current.pairing?.copy(stage = PairingStage.DONE)
        reason != null -> current.pairing?.copy(stage = PairingStage.FAILED, reason = reason)
        else -> null
    }
    current = current.copy(pairing = result)
}

internal fun PhoneEngine.updateInfo(id: String, info: MacInfo) {
    val meta = store.meta(id)
    val name = info.macName.ifBlank { current.macs.getValue(id).name }
    val icon = DeviceIcon.normalize(info.macIcon)?.id ?: meta.macIcon
    store.saveMeta(id, meta.copy(macName = name, macIcon = icon))
    updateMac(id) { it.copy(name = name, icon = meta.iconOverride ?: icon) }
}

internal suspend fun PhoneEngine.removeMac(id: String, notifyPeer: Boolean, forgettingAll: Boolean = false) {
    if (notifyPeer) send(id, Unpair)
    peerOffline(id)
    failTransfers(id)
    stopProbe(id)
    pushDisabled.remove(id)
    clearPendingUnregister(id)
    unregisterPackets.values.removeAll { it == id }
    historyReads.entries.removeAll { it.value.key.macId == id }
    requests.keys.removeAll { it.macId == id }
    drafts.removeAll { it.macId == id }
    if (current.activeRequest?.macId == id) exitRequest()
    vault.removePairing(id)
    store.forget(id)
    val removedTasks = taskOwners.filterValues { it == id }.keys
    taskOwners.keys.removeAll(removedTasks)
    current = current.copy(
        macs = current.macs - id, agents = current.agents - id, follows = current.follows - id,
        watches = current.watches.filterKeys { it.macId != id }, interjects = current.interjects.filterKeys { it.macId != id },
        taskOptions = current.taskOptions - id, taskSkills = current.taskSkills - id, taskTodos = current.taskTodos - id,
        tasks = current.tasks - removedTasks, uploads = current.uploads.filterValues { it.macId != id },
        todos = current.todos - TodoSource.Mac(id), history = current.history.filterNot { it.macId == id },
        titleTimelines = current.titleTimelines.filterNot { it.macId == id },
        sessionHistory = current.sessionHistory.filterKeys { it.macId != id },
        historyExchanges = current.historyExchanges.filterKeys { it.macId != id },
        outbox = current.outbox.filterNot { it.macId == id },
    )
    refreshInbox()
    if (current.macs.isEmpty() && pairing == null) {
        disconnect()
        vault.saveBroker(null)
    }
    if (!forgettingAll) emitTrayChange(EngineEvent.MacUnpaired(id))
}
