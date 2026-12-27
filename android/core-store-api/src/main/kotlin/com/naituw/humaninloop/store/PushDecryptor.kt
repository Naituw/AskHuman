package com.naituw.humaninloop.store

import com.naituw.humaninloop.protocol.AuthenticationException
import com.naituw.humaninloop.protocol.CLOCK_SKEW_MS
import com.naituw.humaninloop.protocol.PUSH_MAX_AGE_MS
import com.naituw.humaninloop.protocol.PushDeliver
import com.naituw.humaninloop.protocol.PushPlain
import com.naituw.humaninloop.protocol.openPush
import com.naituw.humaninloop.protocol.parsePushFrame

const val PUSH_FRESHNESS_PAST_MS = PUSH_MAX_AGE_MS
const val PUSH_FRESHNESS_FUTURE_MS = CLOCK_SKEW_MS

sealed interface PushResult

data class DecryptedPush(val macId: String, val plain: PushPlain) : PushResult {
    enum class Kind {
        ASK, NOTE, CONFIRM, FOLLOW_DONE, FOLLOW_WAITING, FOLLOW_FAILED, FOLLOW_INCOMPLETE, RESOLVED, PROBE, OTHER
    }

    val kind: Kind
        get() = when (plain.k) {
            "ask" -> Kind.ASK
            "note" -> Kind.NOTE
            "confirm" -> Kind.CONFIRM
            "follow.done" -> Kind.FOLLOW_DONE
            "follow.waiting" -> Kind.FOLLOW_WAITING
            "follow.failed" -> Kind.FOLLOW_FAILED
            "follow.incomplete" -> Kind.FOLLOW_INCOMPLETE
            "resolved" -> Kind.RESOLVED
            "probe" -> Kind.PROBE
            else -> Kind.OTHER
        }

    val probeNonce: String? get() = plain.text.takeIf { kind == Kind.PROBE }
}

class PushDecryptor(
    private val vault: Vault,
    private val store: LocalStore,
    private val nowMs: () -> Long = System::currentTimeMillis,
) {
    enum class Failure : PushResult {
        NO_PAYLOAD, MALFORMED, UNKNOWN_MAC, NOT_AUTHENTIC, STALE, DUPLICATE, ALREADY_RESOLVED
    }

    fun decrypt(data: Map<String, String>): PushResult {
        val ah = data["ah"] ?: return Failure.NO_PAYLOAD
        return decrypt(ah.encodeToByteArray(), data["collapseId"])
    }

    fun decrypt(ah: ByteArray, collapseId: String? = null): PushResult {
        val frame = try {
            parsePushFrame(ah)
        } catch (_: IllegalArgumentException) {
            return Failure.MALFORMED
        }
        val pairing = vault.pairing(frame.sender) ?: return Failure.UNKNOWN_MAC
        if (frame.kid != pairing.kid) return Failure.NOT_AUTHENTIC
        val plain = try {
            openPush(pairing.m2p, frame)
        } catch (_: AuthenticationException) {
            return Failure.NOT_AUTHENTIC
        } catch (_: IllegalArgumentException) {
            return Failure.MALFORMED
        }
        return accept(pairing.macId, plain, collapseId)
    }

    /** Call only after authenticating the MQTT envelope and its sender. Probes are FCM-only. */
    fun acceptMqtt(macId: String, delivery: PushDeliver): PushResult {
        if (vault.pairing(macId) == null) return Failure.UNKNOWN_MAC
        val plain = delivery.payload
        if (plain.k == "probe" || (plain.eid != null && plain.eid != delivery.eventId)) return Failure.MALFORMED
        return accept(macId, plain, delivery.collapseId)
    }

    private fun accept(macId: String, plain: PushPlain, collapseId: String?): PushResult {
        val now = nowMs()
        if (plain.ts !in (now - PUSH_FRESHNESS_PAST_MS)..(now + PUSH_FRESHNESS_FUTURE_MS)) return Failure.STALE
        return when (store.recordPush(macId, plain, collapseId, now)) {
            PushDisposition.ACCEPTED -> DecryptedPush(macId, plain)
            PushDisposition.DUPLICATE -> Failure.DUPLICATE
            PushDisposition.ALREADY_RESOLVED -> Failure.ALREADY_RESOLVED
        }
    }
}
