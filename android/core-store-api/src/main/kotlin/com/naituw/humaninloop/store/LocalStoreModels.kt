package com.naituw.humaninloop.store

import com.naituw.humaninloop.protocol.AnnotationItem
import com.naituw.humaninloop.protocol.AnswerItem
import com.naituw.humaninloop.protocol.AnswerSubmit
import com.naituw.humaninloop.protocol.AttachmentAnnotationGroup
import com.naituw.humaninloop.protocol.Caps
import com.naituw.humaninloop.protocol.ConfirmDecide
import com.naituw.humaninloop.protocol.MarkEntry
import com.naituw.humaninloop.protocol.NoteAckBatch
import com.naituw.humaninloop.protocol.RequestSummary
import com.naituw.humaninloop.protocol.RequestView
import com.naituw.humaninloop.protocol.SessionEdit
import com.naituw.humaninloop.protocol.SessionTitleChange
import com.naituw.humaninloop.protocol.TaskCreate
import com.naituw.humaninloop.protocol.TrafficRecord
import com.naituw.humaninloop.protocol.WireCodec
import com.naituw.humaninloop.protocol.WireMessage
import com.naituw.humaninloop.protocol.isValidId
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonElement

@Serializable
data class CachedRequest(
    val macId: String,
    val summary: RequestSummary,
    val view: RequestView? = null,
    val receivedAtMs: Long,
    val unread: Boolean = true,
    val acked: Boolean = false,
    val removedForNow: Boolean = false,
    val model: Int = 3,
) {
    val requestId get() = summary.id
}

@Serializable
data class DraftAttachment(
    val id: String,
    val name: String,
    val mime: String,
    val size: Int,
    val isImage: Boolean,
    val localName: String,
)

@Serializable
data class DraftAnswer(
    val selected: List<Int> = emptyList(),
    val text: String = "",
    val attachments: List<DraftAttachment> = emptyList(),
) {
    val isEmpty get() = selected.isEmpty() && text.isEmpty() && attachments.isEmpty()
}

@Serializable
data class DraftAnnotation(val id: Int, val start: Int, val end: Int, val quote: String, val note: String)

@Serializable
data class Draft(
    val answers: List<DraftAnswer> = emptyList(),
    val todoIds: List<String> = emptyList(),
    val annotations: List<DraftAnnotation> = emptyList(),
    val attachmentAnnotations: List<AttachmentAnnotationGroup> = emptyList(),
    val updatedAtMs: Long = System.currentTimeMillis(),
) {
    val isEmpty get() = answers.all { it.isEmpty } && todoIds.isEmpty() &&
        annotations.isEmpty() && attachmentAnnotations.isEmpty()
}

/** Persist the logical submission. A retry gets a fresh transport envelope and the original body. */
@Serializable
data class OutboxItem(
    val macId: String,
    val clientMsgId: String,
    val type: String,
    val body: JsonElement,
    val createdAtMs: Long,
    val attempts: Int = 0,
    val failure: String? = null,
) {
    constructor(macId: String, message: WireMessage, createdAtMs: Long = System.currentTimeMillis()) : this(
        macId,
        when (message) {
            is AnswerSubmit -> message.clientMsgId
            is ConfirmDecide -> message.clientMsgId
            is TaskCreate -> message.clientMsgId
            is SessionEdit -> message.clientMsgId
            is NoteAckBatch -> message.clientMsgId
            else -> throw IllegalArgumentException("Unsupported outbox message")
        },
        WireCodec.typeOf(message),
        WireCodec.encode(message),
        createdAtMs,
    )

    fun message(): WireMessage = WireCodec.decode(type, body)
}

@Serializable
data class MacMeta(
    val macName: String = "",
    val macIcon: String? = null,
    val aliasName: String? = null,
    val iconOverride: String? = null,
    val lastSeenAtMs: Long? = null,
    val cachedCaps: Caps? = null,
    val marksSnapshot: List<MarkEntry>? = null,
    val marksRev: ULong? = null,
    val lastSyncedAtMs: Long? = null,
    val lastEpoch: String? = null,
    val follow: List<String> = emptyList(),
)

enum class HistoryOutcome { ANSWERED, CANCELLED, EXPIRED, ANSWERED_ELSEWHERE, DISMISSED, ENDED }

@Serializable
data class HistoryEntry(
    val macId: String,
    val macName: String,
    val request: RequestView,
    val outcome: HistoryOutcome,
    val finishedAtMs: Long,
    val receivedAtMs: Long = request.createdAt,
    val id: String = "$macId/${request.id}",
    val by: String? = null,
    val answers: List<AnswerItem> = emptyList(),
    val annotations: List<AnnotationItem> = emptyList(),
    val attachmentAnnotations: List<AttachmentAnnotationGroup> = emptyList(),
    val confirmChoice: String? = null,
    val confirmInput: String? = null,
)

@Serializable
data class SavedTitleTimeline(
    val macId: String,
    val agentKey: String,
    val changes: List<SessionTitleChange>,
    val savedAtMs: Long,
)

@Serializable
data class TrafficLedger(
    val records: List<TrafficRecord> = emptyList(),
    val syncedAt: Map<String, Long> = emptyMap(),
    val localPhoneId: String? = null,
    val observedSince: Map<String, Long> = emptyMap(),
) {
    fun records(broker: String, month: String): List<TrafficRecord> =
        records.filter { it.broker == broker && it.month == month }.sortedBy { it.key }

    /** Peers send cumulative counters, so replay and out-of-order reports must never add twice. */
    fun merge(incoming: List<TrafficRecord>, broker: String, month: String): TrafficLedger {
        val merged = records.associateByTo(linkedMapOf()) { it.key }
        for (record in incoming) {
            if (record.broker != broker || record.month != month || !isValidId(record.macId) ||
                record.updatedAt < 0 || (record.recordedFrom ?: 0) < 0 ||
                (record.kind != "mac" && record.kind != "phone")
            ) continue
            val old = merged[record.key]
            merged[record.key] = if (old == null) record else old.copy(
                bytesIn = maxOf(old.bytesIn, record.bytesIn),
                bytesOut = maxOf(old.bytesOut, record.bytesOut),
                msgsIn = maxOf(old.msgsIn, record.msgsIn),
                msgsOut = maxOf(old.msgsOut, record.msgsOut),
                updatedAt = maxOf(old.updatedAt, record.updatedAt),
                macName = if (record.updatedAt >= old.updatedAt) record.macName ?: old.macName else old.macName,
                recordedFrom = old.recordedFrom?.let { start -> record.recordedFrom?.let { minOf(start, it) } },
                uncertain = old.uncertain || record.uncertain,
            )
        }
        return copy(records = merged.values.toList())
    }

    fun recordedBytes(broker: String, month: String): ULong =
        records(broker, month).fold(0uL) { sum, record ->
            sum.saturatingPlus(record.bytesIn).saturatingPlus(record.bytesOut)
        }

    private val TrafficRecord.kind get() = deviceKind ?: "mac"
    private val TrafficRecord.key get() = "$broker|$month|$kind|$macId"

    private fun ULong.saturatingPlus(other: ULong): ULong =
        if (ULong.MAX_VALUE - this < other) ULong.MAX_VALUE else this + other
}

enum class TrafficReminderStep(val gb: Int) { OFF(0), GB1(1), GB2(2), GB5(5), GB10(10) }

data class TrafficReminder(val gigabytes: Long, val reached: Boolean) {
    companion object {
        fun due(bytes: ULong, step: TrafficReminderStep): TrafficReminder? {
            if (step == TrafficReminderStep.OFF) return null
            val unit = step.gb.toULong() shl 30
            val whole = (bytes / unit).toLong()
            return when {
                bytes % unit >= unit - unit / 5u -> TrafficReminder((whole + 1) * step.gb, false)
                whole > 0 -> TrafficReminder(whole * step.gb, true)
                else -> null
            }
        }
    }
}

enum class DeliveryMode { BG_MQTT, FCM, HYBRID, UNIFIED_PUSH, FOREGROUND_ONLY }

@Serializable
data class UserPreferences(
    val deliveryMode: DeliveryMode = DeliveryMode.FOREGROUND_ONLY,
    val bgKeepAliveSecs: Int = 60,
    val autoAdvance: Boolean = true,
    val phoneName: String = "",
    val phoneIcon: String? = null,
    val romWizardCompleted: Boolean = false,
    val bootRestoreEnabled: Boolean = false,
    val developerMode: Boolean = false,
    val trafficReminderStep: TrafficReminderStep = TrafficReminderStep.GB1,
    val pendingPushUnregisterMacIds: Set<String> = emptySet(),
)

@Serializable
data class AssetKey(val macId: String, val assetId: String, val variant: String? = null)

data class DisplayedRequests(val displayedRequestIds: List<String>, val displayedOverflow: Boolean)

enum class PushDisposition { ACCEPTED, DUPLICATE, ALREADY_RESOLVED }
