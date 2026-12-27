package com.naituw.humaninloop.protocol

import kotlinx.serialization.DeserializationStrategy
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.serializer
import kotlin.reflect.KClass

object WireType {
    const val PAIR_REQUEST = "pair.request"
    const val PAIR_PENDING = "pair.pending"
    const val PAIR_REJECT = "pair.reject"
    const val PAIR_ACCEPT = "pair.accept"
    const val PAIR_DONE = "pair.done"
    const val HELLO = "hello"
    const val HELLO_ACK = "hello.ack"
    const val ERROR = "error"
    const val RESYNC = "resync"
    const val PING = "ping"
    const val PONG = "pong"
    const val MAC_INFO = "mac.info"
    const val UNPAIR = "unpair"
    const val UNPAIRED = "unpaired"
    const val PUSH_REGISTER = "push.register"
    const val PUSH_STATE = "push.state"
    const val PUSH_DELIVER = "push.deliver"
    const val PUSH_ACK = "push.ack"
    const val PUSH_UNREGISTER = "push.unregister"
    const val PUSH_PROBE = "push.probe"
    const val PUSH_PROBE_ACK = "push.probe.ack"
    const val INBOX_SNAPSHOT = "inbox.snapshot"
    const val REQUEST_NEW = "request.new"
    const val REQUEST_GET = "request.get"
    const val REQUEST_FULL = "request.full"
    const val REQUEST_ACK = "request.ack"
    const val REQUEST_SEEN = "request.seen"
    const val REQUEST_RESOLVED = "request.resolved"
    const val ANSWER_SUBMIT = "answer.submit"
    const val ANSWER_ACK = "answer.ack"
    const val NOTE_ACK_BATCH = "note.ackBatch"
    const val NOTE_ACK_BATCH_ACK = "note.ackBatchAck"
    const val CONFIRM_DECIDE = "confirm.decide"
    const val CONFIRM_ACK = "confirm.ack"
    const val AGENTS_SNAPSHOT = "agents.snapshot"
    const val AGENTS_DELTA = "agents.delta"
    const val FOLLOW_SET = "follow.set"
    const val FOLLOW_STATE = "follow.state"
    const val FOLLOW_EVENT = "follow.event"
    const val WATCH_OPEN = "watch.open"
    const val WATCH_CLOSE = "watch.close"
    const val WATCH_FRAME = "watch.frame"
    const val WATCH_CLOSED = "watch.closed"
    const val INTERJECT_SEND = "interject.send"
    const val INTERJECT_ACK = "interject.ack"
    const val INTERJECT_CLEAR = "interject.clear"
    const val INTERJECT_QUERY = "interject.query"
    const val INTERJECT_STATE = "interject.state"
    const val INTERJECT_CONSUMED = "interject.consumed"
    const val TASK_OPTIONS_GET = "task.options.get"
    const val TASK_OPTIONS = "task.options"
    const val TASK_TODOS_GET = "task.todos.get"
    const val TASK_TODOS = "task.todos"
    const val TASK_SKILLS_GET = "task.skills.get"
    const val TASK_SKILLS = "task.skills"
    const val TASK_CREATE = "task.create"
    const val TASK_STATUS = "task.status"
    const val SLOT_TAKE = "slot.take"
    const val SLOT_STATE = "slot.state"
    const val AWAY_STATE = "away.state"
    const val AWAY_SET = "away.set"
    const val AWAY_SESSION_SET = "away.session.set"
    const val MARKS_STATE = "marks.state"
    const val SESSION_EDIT = "session.edit"
    const val SESSION_EDIT_RESULT = "session.edit.result"
    const val TODO_PROJECTS_GET = "todo.projects.get"
    const val TODO_PROJECTS = "todo.projects"
    const val TODO_LIST_GET = "todo.list.get"
    const val TODO_LIST = "todo.list"
    const val TODO_OP = "todo.op"
    const val TODO_ACK = "todo.ack"
    const val TODO_GET = "todo.get"
    const val TODO_DETAIL = "todo.detail"
    const val TODO_WATCH = "todo.watch"
    const val TODO_CHANGED = "todo.changed"
    const val HISTORY_SESSION_GET = "history.session.get"
    const val HISTORY_SESSION = "history.session"
    const val HISTORY_EXCHANGE_GET = "history.exchange.get"
    const val HISTORY_EXCHANGE = "history.exchange"
    const val ASSET_LINK_GET = "asset.link.get"
    const val ASSET_LINK = "asset.link"
    const val ASSET_GET = "asset.get"
    const val ASSET_CHUNK = "asset.chunk"
    const val ASSET_ERROR = "asset.error"
    const val UPLOAD_BEGIN = "upload.begin"
    const val UPLOAD_CHUNK = "upload.chunk"
    const val UPLOAD_ACK = "upload.ack"
    const val UPLOAD_CANCEL = "upload.cancel"
    const val HTML_GET = "asset.html.get"
    const val HTML_CHUNK = "asset.html.chunk"
    const val DIRECT_REQUEST = "direct.request"
    const val DIRECT_OFFER = "direct.offer"
    const val PREVIEW_START = "preview.start"
    const val PREVIEW_READY = "preview.ready"
    const val PREVIEW_DATA = "preview.data"
    const val PREVIEW_END = "preview.end"
    const val TRAFFIC_USAGE = "traffic.usage"
}

/** Encodes only the body. The type travels in the outer PlainMessage.t field. */
object WireCodec {
    val json = Json {
        ignoreUnknownKeys = true
        encodeDefaults = false
    }

    private class Entry(
        val type: String,
        val model: KClass<out WireMessage>,
        val decoder: DeserializationStrategy<WireMessage>,
        val encode: (WireMessage) -> JsonElement,
    )

    private inline fun <reified T : WireMessage> entry(type: String): Entry {
        val codec = serializer<T>()
        return Entry(type, T::class, codec) { json.encodeToJsonElement(codec, it as T) }
    }

    private val entries = listOf(
        entry<PairRequest>(WireType.PAIR_REQUEST),
        entry<PairPending>(WireType.PAIR_PENDING),
        entry<PairReject>(WireType.PAIR_REJECT),
        entry<PairAccept>(WireType.PAIR_ACCEPT),
        entry<PairDone>(WireType.PAIR_DONE),
        entry<Hello>(WireType.HELLO),
        entry<HelloAck>(WireType.HELLO_ACK),
        entry<ErrorBody>(WireType.ERROR),
        entry<Resync>(WireType.RESYNC),
        entry<Ping>(WireType.PING),
        entry<Pong>(WireType.PONG),
        entry<MacInfo>(WireType.MAC_INFO),
        entry<Unpair>(WireType.UNPAIR),
        entry<Unpaired>(WireType.UNPAIRED),
        entry<PushRegister>(WireType.PUSH_REGISTER),
        entry<PushState>(WireType.PUSH_STATE),
        entry<PushDeliver>(WireType.PUSH_DELIVER),
        entry<PushAck>(WireType.PUSH_ACK),
        entry<PushUnregister>(WireType.PUSH_UNREGISTER),
        entry<PushProbe>(WireType.PUSH_PROBE),
        entry<PushProbeAck>(WireType.PUSH_PROBE_ACK),
        entry<InboxSnapshot>(WireType.INBOX_SNAPSHOT),
        entry<RequestNew>(WireType.REQUEST_NEW),
        entry<RequestGet>(WireType.REQUEST_GET),
        entry<RequestFull>(WireType.REQUEST_FULL),
        entry<RequestAck>(WireType.REQUEST_ACK),
        entry<RequestSeen>(WireType.REQUEST_SEEN),
        entry<RequestResolved>(WireType.REQUEST_RESOLVED),
        entry<AnswerSubmit>(WireType.ANSWER_SUBMIT),
        entry<AnswerAck>(WireType.ANSWER_ACK),
        entry<NoteAckBatch>(WireType.NOTE_ACK_BATCH),
        entry<NoteAckBatchAck>(WireType.NOTE_ACK_BATCH_ACK),
        entry<ConfirmDecide>(WireType.CONFIRM_DECIDE),
        entry<ConfirmAck>(WireType.CONFIRM_ACK),
        entry<AgentsSnapshot>(WireType.AGENTS_SNAPSHOT),
        entry<AgentsDelta>(WireType.AGENTS_DELTA),
        entry<FollowSet>(WireType.FOLLOW_SET),
        entry<FollowState>(WireType.FOLLOW_STATE),
        entry<FollowEvent>(WireType.FOLLOW_EVENT),
        entry<WatchOpen>(WireType.WATCH_OPEN),
        entry<WatchClose>(WireType.WATCH_CLOSE),
        entry<WatchFrame>(WireType.WATCH_FRAME),
        entry<WatchClosed>(WireType.WATCH_CLOSED),
        entry<InterjectSend>(WireType.INTERJECT_SEND),
        entry<InterjectAck>(WireType.INTERJECT_ACK),
        entry<InterjectClear>(WireType.INTERJECT_CLEAR),
        entry<InterjectQuery>(WireType.INTERJECT_QUERY),
        entry<InterjectState>(WireType.INTERJECT_STATE),
        entry<InterjectConsumed>(WireType.INTERJECT_CONSUMED),
        entry<TaskOptionsGet>(WireType.TASK_OPTIONS_GET),
        entry<TaskOptions>(WireType.TASK_OPTIONS),
        entry<TaskTodosGet>(WireType.TASK_TODOS_GET),
        entry<TaskTodos>(WireType.TASK_TODOS),
        entry<TaskSkillsGet>(WireType.TASK_SKILLS_GET),
        entry<TaskSkills>(WireType.TASK_SKILLS),
        entry<TaskCreate>(WireType.TASK_CREATE),
        entry<TaskStatus>(WireType.TASK_STATUS),
        entry<SlotTake>(WireType.SLOT_TAKE),
        entry<SlotState>(WireType.SLOT_STATE),
        entry<AwayState>(WireType.AWAY_STATE),
        entry<AwaySet>(WireType.AWAY_SET),
        entry<AwaySessionSet>(WireType.AWAY_SESSION_SET),
        entry<MarksState>(WireType.MARKS_STATE),
        entry<SessionEdit>(WireType.SESSION_EDIT),
        entry<SessionEditResult>(WireType.SESSION_EDIT_RESULT),
        entry<TodoProjectsGet>(WireType.TODO_PROJECTS_GET),
        entry<TodoProjects>(WireType.TODO_PROJECTS),
        entry<TodoListGet>(WireType.TODO_LIST_GET),
        entry<ProjectTodos>(WireType.TODO_LIST),
        entry<TodoOperation>(WireType.TODO_OP),
        entry<TodoAck>(WireType.TODO_ACK),
        entry<TodoGet>(WireType.TODO_GET),
        entry<TodoDetail>(WireType.TODO_DETAIL),
        entry<TodoWatch>(WireType.TODO_WATCH),
        entry<TodoChanged>(WireType.TODO_CHANGED),
        entry<SessionHistoryGet>(WireType.HISTORY_SESSION_GET),
        entry<SessionHistory>(WireType.HISTORY_SESSION),
        entry<HistoryExchangeGet>(WireType.HISTORY_EXCHANGE_GET),
        entry<HistoryExchange>(WireType.HISTORY_EXCHANGE),
        entry<AssetLinkGet>(WireType.ASSET_LINK_GET),
        entry<AssetLink>(WireType.ASSET_LINK),
        entry<AssetGet>(WireType.ASSET_GET),
        entry<AssetChunk>(WireType.ASSET_CHUNK),
        entry<AssetError>(WireType.ASSET_ERROR),
        entry<UploadBegin>(WireType.UPLOAD_BEGIN),
        entry<UploadChunk>(WireType.UPLOAD_CHUNK),
        entry<UploadAck>(WireType.UPLOAD_ACK),
        entry<UploadCancel>(WireType.UPLOAD_CANCEL),
        entry<HtmlGet>(WireType.HTML_GET),
        entry<HtmlChunk>(WireType.HTML_CHUNK),
        entry<DirectRequest>(WireType.DIRECT_REQUEST),
        entry<DirectOffer>(WireType.DIRECT_OFFER),
        entry<PreviewStart>(WireType.PREVIEW_START),
        entry<PreviewReady>(WireType.PREVIEW_READY),
        entry<PreviewData>(WireType.PREVIEW_DATA),
        entry<PreviewEnd>(WireType.PREVIEW_END),
        entry<TrafficUsage>(WireType.TRAFFIC_USAGE),
    )

    private val byType = entries.associateBy { it.type }
    private val byModel = entries.associateBy { it.model }

    // Traffic usage has its own fixture collection outside the v1 message catalog.
    val registeredTypes: Set<String> = byType.keys - WireType.TRAFFIC_USAGE

    fun typeOf(msg: WireMessage): String = byModel.getValue(msg::class).type

    fun decode(type: String, bodyJson: JsonElement): WireMessage {
        val entry = requireNotNull(byType[type]) { "Unknown wire type: $type" }
        return json.decodeFromJsonElement(entry.decoder, bodyJson)
    }

    fun decode(plain: PlainMessage<JsonElement>): WireMessage = decode(plain.t, plain.b)

    fun encode(msg: WireMessage): JsonElement = byModel.getValue(msg::class).encode(msg)

    fun plain(msg: WireMessage, ts: Long, i: String = randomMsgId()): PlainMessage<JsonElement> =
        PlainMessage(i, typeOf(msg), ts, encode(msg))

    fun blobHeader(msg: WireMessage, ts: Long, i: String = randomMsgId()): PlainMessage<JsonElement> {
        val plain = plain(msg, ts, i)
        return plain.copy(b = JsonObject(plain.b.jsonObject - "data"))
    }
}
