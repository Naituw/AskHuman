@file:OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)

package com.naituw.humaninloop.protocol

import kotlinx.serialization.EncodeDefault
import kotlinx.serialization.Required
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonClassDiscriminator
import kotlinx.serialization.json.JsonElement

// WireCodec omits defaults. @EncodeDefault marks fields that default on read but are always written.
sealed interface WireMessage

@Serializable
data class PlainMessage<T>(val i: String, val t: String, val ts: Long, val b: T)

@Serializable
data class Presence(
    val o: Int,
    val t: Long,
    val r: String,
    val u: String? = null,
    @EncodeDefault val fg: Int = 0,
    val e: String? = null,
)

@Serializable
data class PushPlain(
    val k: String,
    val mac: String,
    val agent: String,
    val project: String,
    val text: String,
    val ts: Long,
    val eid: String? = null,
    val rid: String? = null,
    val session: String? = null,
    val requiresReply: Boolean = false,
)

@Serializable
data class TrafficRecord(
    val broker: String,
    val month: String,
    val macId: String,
    val bytesIn: ULong,
    val bytesOut: ULong,
    val msgsIn: ULong,
    val msgsOut: ULong,
    val updatedAt: Long,
    val deviceKind: String? = null,
    val recordedFrom: Long? = null,
    val uncertain: Boolean = false,
    val macName: String? = null,
)

@Serializable
data class TrafficUsage(val records: List<TrafficRecord>, val want: Boolean = false) : WireMessage

// Capabilities and pairing

@Serializable
data class Caps(
    val newTask: Boolean,
    val interject: Boolean,
    val watch: Boolean,
    val bgMqttPush: Boolean = false,
    val pushProbe: Boolean = false,
    val unifiedPush: Boolean = false,
    val trafficUsage: Boolean = false,
    val trafficSync: Boolean = false,
    val liveUpdate: Boolean = false,
    val taskSkills: Boolean = false,
    @EncodeDefault val todos: Boolean = false,
    @EncodeDefault val answerTodos: Boolean = false,
    @EncodeDefault val away: Boolean = false,
    val annotations: Boolean = false,
    val attachmentAnnotations: Boolean = false,
    val htmlAnnotations: Boolean = false,
    val notes: Boolean = false,
    val batchNoteAck: Boolean = false,
    val sessionHistory: Boolean = false,
    val historyPictures: Boolean = false,
    val leanAgents: Boolean = false,
    val binary: Boolean = false,
    val assetPreview: Boolean = false,
    val htmlBlocks: Boolean = false,
    val attachmentLinks: Boolean = false,
    val attachmentImages: Boolean = false,
    val inlineAssets: Boolean = false,
    val messageRefs: Boolean = false,
    val agentRefs: Boolean = false,
    val sessionMarks: Boolean = false,
    val localTransfer: Boolean = false,
)

@Serializable
data class SlotInfo(val active: Boolean, val autoActivation: Boolean)

@Serializable
data class AgentRef(val kind: String, val label: String)

@Serializable
data class ProjectRef(
    val key: String,
    val name: String,
    val repo: String? = null,
)

@Serializable
data class PairRequest(
    val phoneId: String,
    val name: String,
    val ek: String,
    val appVer: String,
    @Required val proto: Int = PROTO_VERSION,
    val platform: String? = null,
) : WireMessage

@Serializable
data class PairPending(val macId: String) : WireMessage

@Serializable
data class PairReject(val reason: String) : WireMessage

@Serializable
data class PairAccept(
    val macId: String,
    val macName: String,
    val caps: Caps,
    val macIcon: String? = null,
) : WireMessage

@Serializable
data class PairDone(
    val name: String,
    val handle: String? = null,
    val env: String? = null,
    val expiresAt: Long? = null,
) : WireMessage

// Session handshake and control

@Serializable
data class Hello(
    val nonce: String,
    val appVer: String,
    val deviceName: String,
    @Required val proto: Int = PROTO_VERSION,
    val platform: String? = null,
    val bgMqttPush: Boolean = false,
    val deferSync: Boolean = false,
    val displayedRequestIds: List<String> = emptyList(),
    val displayedOverflow: Boolean = false,
    val deviceIcon: String? = null,
    val trafficUsage: Boolean = false,
    val lifecycleResults: Boolean = false,
    val trafficSync: Boolean = false,
    val leanWatch: Boolean = false,
    val leanAgents: Boolean = false,
    val compression: Boolean = false,
    val binary: Boolean = false,
    val inlineSnapshot: Boolean = false,
    val inlineAssets: Boolean = false,
    val messageRefs: Boolean = false,
    val agentRefs: Boolean = false,
    val sessionMarks: Boolean = false,
    val deviceKind: String? = null,
    val receivePaused: Boolean = false,
    val macRequestDeflate: Boolean = false,
    val macFullView: Boolean = false,
    val heldRequestIds: List<String> = emptyList(),
    val foreground: Boolean? = null,
) : WireMessage

@Serializable
data class HelloAck(
    val nonce: String,
    val epoch: String,
    val macName: String,
    val caps: Caps,
    val slot: SlotInfo,
    val syncDeferred: Boolean = false,
    val macIcon: String? = null,
    val directHosts: List<String>? = null,
    val directPort: Int? = null,
    val directFixedHost: String? = null,
) : WireMessage

@Serializable
data class ErrorBody(
    val ref: String,
    val code: String,
    val message: String? = null,
) : WireMessage

@Serializable
data class Resync(val stream: String) : WireMessage

@Serializable
data class Ping(val t: Long) : WireMessage

@Serializable
data class Pong(val t: Long) : WireMessage

@Serializable
data class MacInfo(val macName: String, val macIcon: String? = null) : WireMessage

@Serializable
data object Unpair : WireMessage

@Serializable
data object Unpaired : WireMessage

// Push registration, delivery and probes

@Serializable
data class PushRegister(
    val handle: String,
    val env: String,
    val expiresAt: Long,
    val provider: String? = null,
    val verified: Boolean? = null,
    val p256dh: String? = null,
    val auth: String? = null,
) : WireMessage

@Serializable
data class PushState(
    val status: String,
    val provider: String? = null,
    val verified: Boolean? = null,
    val regGeneration: ULong? = null,
    val probeStatus: String? = null,
) : WireMessage

@Serializable
data class PushDeliver(
    val eventId: String,
    val kind: String,
    val collapseId: String,
    val payload: PushPlain,
) : WireMessage

@Serializable
data class PushAck(val eventId: String) : WireMessage

@Serializable
data class PushUnregister(val regGeneration: ULong? = null) : WireMessage

@Serializable
data class PushProbe(
    val probeNonce: String,
    val regGeneration: ULong,
    val delaySecs: UInt? = null,
) : WireMessage

@Serializable
data class PushProbeAck(val probeNonce: String, val regGeneration: ULong) : WireMessage

// Requests and inbox

@Serializable
data class AssetRef(
    val assetId: String,
    val name: String,
    val size: ULong,
    val mime: String,
    val isImage: Boolean,
    val thumb: String? = null,
    val tooLarge: Boolean = false,
    val gone: Boolean = false,
    val preview: Boolean = false,
    val projectFileLinks: Boolean = false,
    val sha256: String? = null,
)

@Serializable
data class OptionView(
    val text: String,
    val recommended: Boolean,
    val todo: Boolean = false,
)

@Serializable
data class QuestionView(val text: String, val options: List<OptionView>)

@Serializable
data class MessageView(val text: String, val files: List<AssetRef>)

@Serializable
data class AskView(
    val isMarkdown: Boolean,
    val message: MessageView,
    val questions: List<QuestionView>,
    val selectOnly: Boolean,
    val single: Boolean,
    val whatsNext: Boolean = false,
    val quickReplies: List<String> = emptyList(),
    val annotatable: Boolean = false,
    val todoQueue: Boolean = false,
    @SerialName("async") val isNote: Boolean = false,
    val awayReport: Boolean = false,
    val replyMode: String? = null,
    val quickReply: Boolean? = null,
)

@Serializable
data class ConfirmFieldView(
    val id: String,
    val label: String,
    val value: String,
    val kind: String,
)

@Serializable
data class ConfirmDetailView(val summary: String, val bodyMd: String) {
    val trimmedBody: String get() = bodyMd.trim()

    /** Trimmed summary shown above the body, omitted when blank or identical to the trimmed body. */
    val distinctSummary: String?
        get() = summary.trim().takeIf { it.isNotEmpty() && it != trimmedBody }
}

@Serializable
data class ConfirmChoiceView(
    val wireIndex: Int,
    val label: String,
    val description: String,
    val role: String,
    val recommended: Boolean,
)

@Serializable
data class ConfirmInputView(
    val id: String,
    val label: String,
    val placeholder: String,
    val maxChars: Int,
    val visibleWhenIndex: Int? = null,
    val visibleWhenIndices: List<Int>? = null,
    val required: Boolean = false,
)

@Serializable
data class ConfirmView(
    val title: String,
    val context: List<ConfirmFieldView>,
    val detail: ConfirmDetailView,
    val choices: List<ConfirmChoiceView>,
    val submitLabel: String,
    val expiresAt: Long,
    val defaultIndex: Int? = null,
    val input: ConfirmInputView? = null,
    val dismissIndex: Int? = null,
)

@Serializable
data class ContextUsageView(
    val usedTokens: ULong,
    val windowTokens: ULong,
    val remainingPercent: Int,
    val estimated: Boolean = false,
)

@Serializable
data class RequestSessionInfo(
    val model: String? = null,
    val reasoning: String? = null,
    val speed: TaskSpeed? = null,
    val maxMode: Boolean? = null,
    val context: ContextUsageView? = null,
    val workspace: String? = null,
    val reportedAt: Long? = null,
)

@Serializable
enum class InlineAssetStatus {
    @SerialName("file") FILE,
    @SerialName("directory") DIRECTORY,
    @SerialName("missing") MISSING,
    @SerialName("too_large") TOO_LARGE,
}

@Serializable
data class InlineAssetRef(
    val refKeys: List<String>,
    val status: InlineAssetStatus,
    val asset: AssetRef? = null,
    val name: String? = null,
)

@Serializable
data class RefView(
    val kind: String,
    val id: String,
    val state: String,
    val project: String? = null,
    val resolvedId: String? = null,
    val agentKind: String? = null,
    val title: String? = null,
    val ambiguous: Boolean = false,
)

@Serializable
data class RequestView(
    val id: String,
    val kind: String,
    val createdAt: Long,
    val agent: AgentRef,
    val project: ProjectRef,
    val source: String,
    val contentHash: String,
    val sequence: ULong? = null,
    val sessionTitle: String? = null,
    val agentKey: String? = null,
    val sessionInfo: RequestSessionInfo? = null,
    val truncated: Boolean = false,
    val escalated: Boolean = false,
    val noteAlert: Boolean = false,
    val ask: AskView? = null,
    val confirm: ConfirmView? = null,
    val inlineAssets: List<InlineAssetRef> = emptyList(),
    val refs: List<RefView> = emptyList(),
    val popupKind: String? = null,
) {
    val isQuietNote: Boolean get() = ask?.isNote == true && !noteAlert
}

/** One missing sequence switches the whole session to the legacy timestamp order. */
fun List<RequestView>.inPageOrder(): List<RequestView> {
    val primary = if (all { it.sequence != null }) compareBy<RequestView> { it.sequence }
    else compareBy<RequestView> { it.createdAt }
    return sortedWith(primary.thenComparator { a, b -> compareIds(a.id, b.id) })
}

// Unicode scalar order is UTF-8 byte order, including for supplementary characters.
private fun compareIds(a: String, b: String): Int {
    var index = 0
    while (index < minOf(a.length, b.length)) {
        val left = a.codePointAt(index)
        val right = b.codePointAt(index)
        if (left != right) return left.compareTo(right)
        index += Character.charCount(left)
    }
    return a.length.compareTo(b.length)
}

@Serializable
data class RequestSummary(
    val id: String,
    val kind: String,
    val project: ProjectRef,
    val agent: AgentRef,
    val createdAt: Long,
    val preview: String,
    val contentHash: String,
    val size: ULong,
    val sessionTitle: String? = null,
    val escalated: Boolean = false,
    val popupKind: String? = null,
    val noteAlert: Boolean = false,
)

@Serializable
data class ResolvedOutcome(
    val id: String,
    val how: String,
    val resolvedAtMs: Long,
    val thisDesktopWon: Boolean? = null,
    val by: String? = null,
    val cancelReason: String? = null,
)

@Serializable
data class InboxSnapshot(
    val epoch: String,
    val rev: ULong,
    val items: List<RequestSummary>,
    val inlineViews: List<RequestView> = emptyList(),
    val resolvedOutcomes: List<ResolvedOutcome> = emptyList(),
) : WireMessage

@Serializable
data class RequestNew(
    val rev: ULong,
    val request: RequestView,
    val full: Boolean,
) : WireMessage

@Serializable
data class RequestGet(val requestId: String) : WireMessage

@Serializable
data class RequestFull(val request: RequestView) : WireMessage

@Serializable
data class RequestAck(val requestId: String) : WireMessage

@Serializable
data class RequestSeen(val requestId: String) : WireMessage

@Serializable
data class RequestResolved(
    val rev: ULong,
    val requestId: String,
    val how: String,
    val by: String? = null,
    val cancelReason: String? = null,
) : WireMessage

// Answers and annotations

@Serializable
data class AnswerItem(
    val q: Int,
    @EncodeDefault val sel: List<Int> = emptyList(),
    val text: String? = null,
    @EncodeDefault val images: List<String> = emptyList(),
    @EncodeDefault val files: List<String> = emptyList(),
)

@Serializable
data class AnnotationItem(val quote: String, val note: String)

@Serializable
@JsonClassDiscriminator("kind")
sealed interface AttachmentAnnotationTarget {
    @Serializable
    @SerialName("attachment")
    data class Attachment(
        val index: Int? = null,
        val path: String? = null,
        val assetId: String? = null,
        val name: String? = null,
    ) : AttachmentAnnotationTarget

    @Serializable
    @SerialName("linkedFile")
    data class LinkedFile(val path: String, val name: String? = null) : AttachmentAnnotationTarget

    @Serializable
    @SerialName("replyImage")
    data class ReplyImage(
        val questionIndex: Int,
        val imageIndex: Int? = null,
        val imageId: String? = null,
        val uploadId: String? = null,
        val filename: String? = null,
    ) : AttachmentAnnotationTarget

    @Serializable
    @SerialName("inlineHtml")
    data class InlineHtml(val blockIndex: Int, val label: String? = null) : AttachmentAnnotationTarget
}

@Serializable
enum class TextAnnotationViewMode {
    @SerialName("rendered") RENDERED,
    @SerialName("raw") RAW,
}

@Serializable
enum class DiffSide {
    @SerialName("old") OLD,
    @SerialName("new") NEW,
}

@Serializable
data class TextAttachmentEntry(
    val quote: String,
    val note: String,
    val viewMode: TextAnnotationViewMode? = null,
    val lineStart: Int? = null,
    val lineEnd: Int? = null,
    val heading: String? = null,
    val diffSide: DiffSide? = null,
    val start: Int? = null,
    val end: Int? = null,
)

@Serializable
@JsonClassDiscriminator("kind")
sealed interface ImageMarkGeometry {
    @Serializable
    @SerialName("box")
    data class Box(val x: Double, val y: Double, val w: Double, val h: Double) : ImageMarkGeometry

    @Serializable
    @SerialName("arrow")
    data class Arrow(val x1: Double, val y1: Double, val x2: Double, val y2: Double) : ImageMarkGeometry

    @Serializable
    @SerialName("pin")
    data class Pin(val x: Double, val y: Double) : ImageMarkGeometry
}

@Serializable
data class ImageMark(
    val number: Int,
    val geometry: ImageMarkGeometry,
    val note: String? = null,
)

@Serializable
data class HtmlRect(
    val x: Int,
    val y: Int,
    val w: Int,
    val h: Int,
)

@Serializable
data class HtmlViewport(val width: Int, val height: Int)

@Serializable
data class HtmlAreaElement(val label: String, val selector: String)

@Serializable
@JsonClassDiscriminator("kind")
sealed interface HtmlAnnotationEntry {
    val number: Int
    val note: String?

    @Serializable
    @SerialName("element")
    data class Element(
        override val number: Int,
        val label: String,
        val selector: String,
        val bbox: HtmlRect,
        val htmlSnippet: String? = null,
        override val note: String? = null,
    ) : HtmlAnnotationEntry

    @Serializable
    @SerialName("area")
    data class Area(
        override val number: Int,
        val bbox: HtmlRect,
        val container: String? = null,
        val elements: List<HtmlAreaElement> = emptyList(),
        @EncodeDefault val totalElements: Int = 0,
        override val note: String? = null,
    ) : HtmlAnnotationEntry

    @Serializable
    @SerialName("text")
    data class Text(
        override val number: Int,
        val quote: String,
        val label: String,
        val selector: String,
        val prefix: String? = null,
        val suffix: String? = null,
        val bbox: HtmlRect? = null,
        override val note: String? = null,
    ) : HtmlAnnotationEntry
}

@Serializable
@JsonClassDiscriminator("kind")
sealed interface AttachmentAnnotationGroup {
    val target: AttachmentAnnotationTarget

    @Serializable
    @SerialName("text")
    data class Text(
        override val target: AttachmentAnnotationTarget,
        @EncodeDefault val entries: List<TextAttachmentEntry> = emptyList(),
    ) : AttachmentAnnotationGroup

    @Serializable
    @SerialName("image")
    data class Image(
        override val target: AttachmentAnnotationTarget,
        @EncodeDefault val marks: List<ImageMark> = emptyList(),
        val annotatedPath: String? = null,
        val originalPath: String? = null,
        val bakedWidth: Int? = null,
        val bakedHeight: Int? = null,
        val naturalWidth: Int? = null,
        val naturalHeight: Int? = null,
    ) : AttachmentAnnotationGroup

    @Serializable
    @SerialName("html")
    data class Html(
        override val target: AttachmentAnnotationTarget,
        @EncodeDefault val entries: List<HtmlAnnotationEntry> = emptyList(),
        val viewport: HtmlViewport? = null,
    ) : AttachmentAnnotationGroup
}

@Serializable
data class AnswerSubmit(
    val clientMsgId: String,
    val requestId: String,
    val action: String,
    @EncodeDefault val answers: List<AnswerItem> = emptyList(),
    val todoIds: List<String> = emptyList(),
    val directive: AnswerDirective? = null,
    val annotations: List<AnnotationItem> = emptyList(),
    val attachmentAnnotations: List<AttachmentAnnotationGroup> = emptyList(),
    val wake: Boolean = false,
) : WireMessage

@Serializable
data class AnswerDirective(
    val kind: String,
    val scope: String,
    val note: String? = null,
)

@Serializable
data class AnswerAck(
    val clientMsgId: String,
    val requestId: String,
    val status: String,
    val reason: String? = null,
) : WireMessage

@Serializable
data class NoteAckBatch(val clientMsgId: String, val requestIds: List<String>) : WireMessage

@Serializable
data class NoteAckBatchItem(
    val requestId: String,
    val status: String,
    val reason: String? = null,
)

@Serializable
data class NoteAckBatchAck(
    val clientMsgId: String,
    val results: List<NoteAckBatchItem>,
    val rev: ULong? = null,
) : WireMessage

@Serializable
data class ConfirmDecide(
    val clientMsgId: String,
    val requestId: String,
    val wireIndex: Int? = null,
    val dismiss: Boolean = false,
    val input: String? = null,
) : WireMessage

@Serializable
data class ConfirmAck(
    val clientMsgId: String,
    val requestId: String,
    val status: String,
    val reason: String? = null,
) : WireMessage

// Agents, watches and interjections

@Serializable
data class CanInterject(val ok: Boolean, val reason: String? = null)

@Serializable
data class AgentTurnResult(
    val outcome: String,
    val at: ULong,
    val id: String? = null,
    val source: String? = null,
    val turnId: String? = null,
    val reason: String? = null,
    val summary: String? = null,
)

@Serializable
data class AgentView(
    val key: String,
    val kind: String,
    val kindLabel: String,
    val sessionId: String,
    val title: String,
    val project: ProjectRef,
    val state: String,
    val startedAt: Long,
    val lastActivityAt: Long,
    val activeElapsedSecs: ULong,
    val turnSteps: ULong,
    val canInterject: CanInterject,
    val followed: Boolean,
    val currentTool: String? = null,
    val waitingRequestId: String? = null,
    val waitingPreview: String? = null,
    val pendingInterject: ULong = 0uL,
    val editableInterject: ULong? = null,
    val lastTurnFailed: Boolean = false,
    val lastTurnResult: AgentTurnResult? = null,
    val parentSessionId: String? = null,
    val spawnLabel: String? = null,
    val supervisorSessionId: String? = null,
    val waitingSupervisor: Boolean = false,
    val silent: Boolean = false,
    val placementLabel: String? = null,
    val cwd: String? = null,
    val spawnedByCollab: Boolean = false,
    val quiescence: String? = null,
)

@Serializable
data class AgentsSnapshot(
    val epoch: String,
    val rev: ULong,
    val agents: List<AgentView>,
) : WireMessage

@Serializable
data class AgentsDelta(
    val rev: ULong,
    @EncodeDefault val upsert: List<AgentView> = emptyList(),
    @EncodeDefault val remove: List<String> = emptyList(),
) : WireMessage

@Serializable
data class FollowSet(
    val clientMsgId: String,
    val agentKey: String,
    val on: Boolean,
) : WireMessage

@Serializable
data class FollowState(
    val rev: ULong,
    val keys: List<String>,
    val error: String? = null,
) : WireMessage

@Serializable
data class FollowEvent(
    val agentKey: String,
    val kind: String,
    val title: String,
    val project: String,
    val preview: String,
) : WireMessage

@Serializable
data class WatchOpen(val agentKey: String) : WireMessage

@Serializable
data class WatchClose(val agentKey: String) : WireMessage

@Serializable
data class WatchFrame(
    val agentKey: String,
    val seq: ULong,
    val frame: JsonElement,
) : WireMessage

@Serializable
data class WatchClosed(val agentKey: String, val reason: String) : WireMessage

@Serializable
data class InterjectSend(
    val clientMsgId: String,
    val agentKey: String,
    val text: String,
    @EncodeDefault val files: List<String> = emptyList(),
    val expectedRevision: ULong? = null,
) : WireMessage

@Serializable
data class InterjectAck(
    val clientMsgId: String,
    val agentKey: String,
    val status: String,
    val pending: ULong,
    val reason: String? = null,
    val notificationRegistered: Boolean? = null,
) : WireMessage

@Serializable
data class InterjectClear(val clientMsgId: String, val agentKey: String) : WireMessage

@Serializable
data class InterjectQuery(
    val agentKey: String,
    val editable: Boolean? = null,
    val take: Boolean? = null,
    val clientMsgId: String? = null,
) : WireMessage

@Serializable
data class InterjectState(
    val agentKey: String,
    val pending: ULong,
    val text: String? = null,
    val editable: ULong? = null,
    val revision: ULong? = null,
    val recalled: ULong? = null,
    val clientMsgId: String? = null,
) : WireMessage

@Serializable
data class InterjectConsumed(val agentKey: String) : WireMessage

// Task creation

@Serializable
data class TaskOptionsGet(
    val reqId: String? = null,
    val forceReload: Boolean? = null,
    val agentKind: String? = null,
) : WireMessage

@Serializable
data class WorkspaceOption(
    val id: String,
    val label: String,
    val subtitle: String,
    val pinned: Boolean,
    val lastUsedAt: Long,
)

@Serializable
data class ModelOption(
    val id: String,
    val label: String,
    val note: String? = null,
    val efforts: List<String>? = null,
    val defaultEffort: String? = null,
    val fastSupported: Boolean? = null,
    val maxRequired: Boolean? = null,
)

@Serializable
data class DefaultModel(
    val label: String? = null,
    val efforts: List<String>? = null,
    val defaultEffort: String? = null,
    val fastSupported: Boolean? = null,
    val maxRequired: Boolean? = null,
)

@Serializable
data class AgentOption(
    val kind: String,
    val label: String,
    val ready: Boolean,
    val subtitle: String,
    val permissionSelectable: Boolean,
    val reason: String? = null,
    val models: List<ModelOption>? = null,
    val defaultModel: DefaultModel? = null,
    val speedControl: Boolean? = null,
    val maxControl: Boolean? = null,
    val markPreset: Boolean? = null,
)

@Serializable
data class TaskOptions(
    val enabled: Boolean,
    val permissionMode: String,
    val workspaces: List<WorkspaceOption>,
    val agents: List<AgentOption>,
    val reqId: String? = null,
    val attachmentsSupported: Boolean? = null,
    val blocked: String? = null,
) : WireMessage

@Serializable
data class TaskTodosGet(val workspaceId: String) : WireMessage

@Serializable
data class TodoOption(
    val id: String,
    val text: String,
    val auto: Boolean,
    val attachments: ULong,
)

@Serializable
data class TaskTodos(
    val workspaceId: String,
    val todos: List<TodoOption>,
    val overflow: ULong,
) : WireMessage

@Serializable
enum class SkillScope {
    @SerialName("project") PROJECT,
    @SerialName("user") USER,
    @SerialName("plugin") PLUGIN,
    @SerialName("builtin") BUILTIN,
}

@Serializable
enum class SkillDeliveryMode {
    @SerialName("nativeMulti") NATIVE_MULTI,
    @SerialName("firstNativeRestGuided") FIRST_NATIVE_REST_GUIDED,
    @SerialName("guidedAll") GUIDED_ALL,
}

@Serializable
data class SkillOption(
    val name: String,
    val scope: SkillScope,
    val displayName: String? = null,
    val description: String? = null,
)

@Serializable
data class TaskSkillsGet(
    val reqId: String,
    val workspaceId: String,
    val agentKind: String,
    val forceReload: Boolean? = null,
) : WireMessage

@Serializable
data class TaskSkills(
    val reqId: String,
    val workspaceId: String,
    val agentKind: String,
    val status: String,
    val deliveryMode: SkillDeliveryMode,
    val skills: List<SkillOption>,
    val truncated: Boolean? = null,
) : WireMessage

@Serializable
enum class TaskSpeed {
    @SerialName("standard") STANDARD,
    @SerialName("fast") FAST,
}

@Serializable
data class TaskCreate(
    val clientMsgId: String,
    val workspaceId: String,
    val agentKind: String,
    val permission: String,
    val text: String,
    val todoId: String? = null,
    val model: String? = null,
    val effort: String? = null,
    val speed: TaskSpeed? = null,
    val allowMax: Boolean? = null,
    val files: List<String>? = null,
    val mark: MarkView? = null,
    val skills: List<String> = emptyList(),
) : WireMessage

@Serializable
data class TaskStatus(
    val clientMsgId: String,
    val stage: String,
    val reason: String? = null,
    val agentKey: String? = null,
    val launchTarget: String? = null,
) : WireMessage

// Slots, away mode and session edits

@Serializable
data class SlotTake(val clientMsgId: String) : WireMessage

@Serializable
data class SlotState(
    val rev: ULong,
    val active: Boolean,
    val autoActivation: Boolean,
) : WireMessage

@Serializable
data class AwayGlobal(
    val sinceMs: Long,
    val note: String? = null,
    @EncodeDefault val replies: Int = 0,
)

@Serializable
data class AwaySession(
    val sessionId: String,
    val mode: String,
    val sinceMs: Long,
    val note: String? = null,
    @EncodeDefault val replies: Int = 0,
)

@Serializable
data class AwayState(
    val rev: ULong,
    val global: AwayGlobal? = null,
    @EncodeDefault val sessions: List<AwaySession> = emptyList(),
    @EncodeDefault val escalatedWaiting: Int = 0,
    val muteAll: Boolean? = null,
    val pausedSinceMs: Long? = null,
) : WireMessage

@Serializable
data class AwaySet(
    val clientMsgId: String,
    val on: Boolean,
    val note: String? = null,
    val muteAll: Boolean? = null,
) : WireMessage

@Serializable
data class AwaySessionSet(
    val clientMsgId: String,
    val sessionId: String,
    val setting: String,
    val note: String? = null,
) : WireMessage

@Serializable
data class MarkView(
    val glyph: String,
    val color: String,
    val label: String = "",
)

@Serializable
data class MarkEntry(
    val key: String,
    val glyph: String,
    val color: String,
    val updatedAtMs: ULong,
    val label: String = "",
)

@Serializable
data class MarksState(val rev: ULong, val marks: List<MarkEntry>) : WireMessage

@Serializable
enum class SessionEditOp {
    @SerialName("setMark") SET_MARK,
    @SerialName("setTitle") SET_TITLE,
}

@Serializable
data class SessionEdit(
    val clientMsgId: String,
    val agentKey: String,
    val op: SessionEditOp,
    val mark: MarkView? = null,
    val title: String? = null,
) : WireMessage

@Serializable
data class SessionTitleLayer(
    val id: String,
    val state: String,
    val detail: String,
    val level: String? = null,
)

@Serializable
data class SessionTitleView(val title: String, val layers: List<SessionTitleLayer>)

@Serializable
data class SessionEditResult(
    val clientMsgId: String,
    val agentKey: String,
    val op: SessionEditOp,
    val ok: Boolean,
    val error: String? = null,
    val mark: MarkView? = null,
    val title: SessionTitleView? = null,
) : WireMessage

// Todos

@Serializable
data object TodoProjectsGet : WireMessage

@Serializable
data class TodoProjectRow(
    val id: String,
    val name: String,
    val pending: ULong,
    val history: ULong,
    val scope: String,
    val section: String,
    val hint: String? = null,
    val repo: String? = null,
    val agent: String? = null,
    val macs: List<String> = emptyList(),
)

@Serializable
data class TodoSyncDevice(
    val name: String,
    val lastSyncMs: ULong,
    val thisMac: Boolean,
)

@Serializable
data class TodoSyncInfo(
    val syncing: Boolean,
    val helper: String,
    val unsynced: ULong,
    val lastPullMs: ULong,
    val lastPushMs: ULong,
    val devices: List<TodoSyncDevice>,
    val paused: String? = null,
)

@Serializable
data class TodoProjects(
    val rev: ULong,
    val mode: String,
    val projects: List<TodoProjectRow>,
    val sync: TodoSyncInfo? = null,
    val truncated: Boolean = false,
) : WireMessage

@Serializable
data class TodoListGet(val id: String) : WireMessage

@Serializable
data class TodoAttachmentHint(val n: ULong, val dev: String)

@Serializable
data class TodoItem(
    val id: String,
    val text: String,
    val createdAtMs: ULong,
    val agent: String? = null,
    val auto: Boolean = false,
    val att: ULong = 0uL,
    val by: String? = null,
    val attOn: TodoAttachmentHint? = null,
    val claimedBy: String? = null,
    val reminderOnly: Boolean = false,
    val waiting: Boolean = false,
    val thread: ULong = 0uL,
)

@Serializable
data class TodoDoneItem(
    val id: String,
    val text: String,
    val createdAtMs: ULong,
    val doneAtMs: ULong,
    val agent: String? = null,
    val att: ULong = 0uL,
    val doneOn: String? = null,
    val doneBy: String? = null,
    val thread: ULong = 0uL,
)

@Serializable
data class ProjectTodos(
    val id: String,
    val found: Boolean,
    val rev: ULong,
    val name: String,
    val canAuto: Boolean,
    val pending: List<TodoItem>,
    val pendingTotal: ULong,
    val history: List<TodoDoneItem>,
    val historyTotal: ULong,
) : WireMessage

@Serializable
data class TodoOperation(
    val clientMsgId: String,
    val id: String,
    val op: String,
    val todoId: String? = null,
    val text: String? = null,
    val auto: Boolean? = null,
    val order: List<String>? = null,
    val on: Boolean? = null,
) : WireMessage

@Serializable
data class TodoAck(
    val clientMsgId: String,
    val status: String,
    val reason: String? = null,
    val todoId: String? = null,
    val list: ProjectTodos? = null,
) : WireMessage

@Serializable
data class TodoGet(val todoId: String) : WireMessage

@Serializable
data class TodoThreadFile(val name: String, val size: ULong)

@Serializable
data class TodoThreadOption(val text: String, val recommended: Boolean = false)

@Serializable
data class TodoThreadAnswer(
    val atMs: ULong,
    val human: Boolean = false,
    val by: String? = null,
    val selected: List<String> = emptyList(),
    val text: String? = null,
)

@Serializable
data class TodoThreadEntry(
    val id: String,
    val atMs: ULong,
    val kind: String,
    val text: String,
    val human: Boolean = false,
    val by: String? = null,
    val files: List<TodoThreadFile> = emptyList(),
    val options: List<TodoThreadOption> = emptyList(),
    val answer: TodoThreadAnswer? = null,
)

@Serializable
data class TodoDetailProject(val id: String, val name: String)

@Serializable
data class TodoDetail(
    val todoId: String,
    val found: Boolean,
    val rev: ULong,
    val state: String,
    val text: String,
    val createdAtMs: ULong,
    val thread: List<TodoThreadEntry>,
    val threadTotal: ULong,
    val project: TodoDetailProject? = null,
    val agent: String? = null,
    val att: ULong = 0uL,
    val claimedBy: String? = null,
    val claimUntilMs: ULong = 0uL,
    val reminderOnly: Boolean = false,
    val doneAtMs: ULong = 0uL,
    val doneBy: String? = null,
) : WireMessage

@Serializable
data class TodoWatch(val on: Boolean) : WireMessage

@Serializable
data class TodoChanged(val rev: ULong) : WireMessage

// Session history

@Serializable
data class SessionHistoryGet(
    val reqId: String,
    val agentKey: String,
    val beforeMs: Long,
    val limit: Int,
    val beforeId: String? = null,
    val pictures: Boolean = false,
    val inlineAssets: Boolean = false,
    val refs: Boolean = false,
    val agentRefs: Boolean = false,
) : WireMessage

@Serializable
data class SessionQuestion(
    val text: String,
    val selected: List<String> = emptyList(),
    val input: String? = null,
    val images: ULong = 0uL,
    val files: ULong = 0uL,
    val pictures: List<AssetRef> = emptyList(),
)

@Serializable
data class SessionNoteReply(
    val delivery: String,
    val text: String,
    val attachments: ULong = 0uL,
    val notes: ULong = 0uL,
)

@Serializable
data class SessionTextAnnotation(
    val quote: String,
    val note: String,
    val location: String? = null,
)

@Serializable
data class SessionAttachmentAnnotation(
    val kind: String,
    val name: String,
    val pictureId: String? = null,
    val blockIndex: Int? = null,
    val viewport: HtmlViewport? = null,
    val entries: List<SessionTextAnnotation> = emptyList(),
    val marks: List<ImageMark> = emptyList(),
    val htmlEntries: List<HtmlAnnotationEntry> = emptyList(),
)

@Serializable
data class SessionExchange(
    val id: String,
    val at: Long,
    val channel: String,
    val message: String,
    val qs: List<SessionQuestion>,
    val askedAt: Long? = null,
    val markdown: Boolean = false,
    val attachments: ULong = 0uL,
    val pictures: List<AssetRef> = emptyList(),
    val notes: ULong = 0uL,
    val attachmentAnnotations: List<SessionAttachmentAnnotation> = emptyList(),
    @SerialName("async") val isNote: Boolean = false,
    val awayReport: Boolean = false,
    val noteReply: SessionNoteReply? = null,
    val inlineAssets: List<InlineAssetRef> = emptyList(),
    val refs: List<RefView> = emptyList(),
)

@Serializable
data class SessionTitleChange(
    val t: Long,
    val title: String,
    val src: String,
)

@Serializable
data class SessionHistory(
    val reqId: String,
    val agentKey: String,
    val items: List<SessionExchange>,
    val more: Boolean,
    val titleHistory: List<SessionTitleChange> = emptyList(),
) : WireMessage

@Serializable
data class HistoryExchangeGet(
    val reqId: String,
    val id: String,
    val inlineAssets: Boolean = false,
    val refs: Boolean = false,
    val agentRefs: Boolean = false,
) : WireMessage

@Serializable
data class HistoryExchange(
    val reqId: String,
    val id: String,
    val item: SessionExchange? = null,
) : WireMessage

// Attachment download and upload

@Serializable
data class AssetLinkGet(
    val reqId: String,
    val assetId: String,
    val refKey: String,
    val image: Boolean = false,
) : WireMessage

@Serializable
data class AssetLink(
    val reqId: String,
    val asset: AssetRef? = null,
    val reason: String? = null,
) : WireMessage

@Serializable
data class AssetGet(
    val assetId: String,
    val from: ULong,
    val count: ULong,
    val variant: String? = null,
) : WireMessage

@Serializable
data class AssetChunk(
    val assetId: String,
    val index: ULong,
    val total: ULong,
    val size: ULong,
    val sha256: String? = null,
    val variant: String? = null,
    @EncodeDefault val data: String = "",
) : WireMessage

@Serializable
data class AssetError(val assetId: String, val reason: String) : WireMessage

@Serializable
data class UploadScope(
    val requestId: String? = null,
    val agentKey: String? = null,
    val taskId: String? = null,
)

@Serializable
data class UploadBegin(
    val uploadId: String,
    val name: String,
    val mime: String,
    val size: ULong,
    val chunks: ULong,
    val sha256: String,
    val scope: UploadScope,
) : WireMessage

@Serializable
data class UploadChunk(
    val uploadId: String,
    val index: ULong,
    @EncodeDefault val data: String = "",
) : WireMessage

@Serializable
data class UploadAck(
    val uploadId: String,
    val nextIndex: ULong,
    val status: String,
    val reason: String? = null,
) : WireMessage

@Serializable
data class UploadCancel(val uploadId: String) : WireMessage

@Serializable
data class HtmlRange(val start: Int, val size: Int)

@Serializable
data class HtmlGet(
    val assetId: String,
    val ticket: String,
    val ranges: List<HtmlRange>,
) : WireMessage

@Serializable
data class HtmlChunk(
    val assetId: String,
    val ticket: String,
    val index: ULong,
    val total: ULong,
    val deflated: Boolean,
    val sha256: String? = null,
) : WireMessage

// Direct transfer and localhost preview

@Serializable
data class DirectRequest(val id: String, val close: Boolean = false) : WireMessage

@Serializable
data class DirectOffer(
    val id: String,
    val hosts: List<String>,
    val port: Int,
    val secret: String,
) : WireMessage

@Serializable
data class PreviewStart(val id: String, val broker: Boolean) : WireMessage

@Serializable
data class PreviewReady(val id: String) : WireMessage

@Serializable
data class PreviewData(val id: String, val seq: ULong) : WireMessage

@Serializable
data class PreviewEnd(val id: String) : WireMessage
