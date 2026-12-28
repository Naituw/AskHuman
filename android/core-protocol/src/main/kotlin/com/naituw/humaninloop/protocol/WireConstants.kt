package com.naituw.humaninloop.protocol

const val PROTO_VERSION = 1
const val DIRECT_USER = "direct"
const val KID_TICKET = 0
const val KID_PAIR = 1

const val MAX_ENVELOPE_BYTES = 900_000
const val MAX_PLAINTEXT_BYTES = 512 * 1024
const val MAX_BLOB_HEADER_BYTES = 4096
const val MIN_COMPRESS_BYTES = 512
const val INLINE_REQUEST_BYTES = 128 * 1024
const val SNAPSHOT_INLINE_MAX_COUNT = 3
const val SNAPSHOT_INLINE_VIEW_MAX_BYTES = 32 * 1024
const val SNAPSHOT_INLINE_TOTAL_MAX_BYTES = 192 * 1024
const val THUMB_MAX_BYTES = 24 * 1024
const val ASSET_CHUNK_BYTES = 192 * 1024
const val UPLOAD_ACK_EVERY_CHUNKS = 4
const val MAX_ASSET_BYTES = 10 * 1024 * 1024
const val MAX_NOTE_ACK_BATCH = 64
const val MAX_REPLY_ATTACHMENTS = 5
const val MAX_IMAGE_EDGE = 2048
const val MAX_ASSET_CHUNKS_PER_GET = 8
const val MAX_REQUEST_IMAGES = 20
const val MAX_INLINE_ASSETS = 32
const val MAX_MESSAGE_REFS = 32
const val MAX_ANSWER_TEXT_CHARS = 64 * 1024
const val MAX_TASK_SKILLS = 8
const val MAX_SYNCED_MARKS = 1000

const val MAX_ANNOTATIONS = 20
const val MAX_ATTACHMENT_ANNOTATIONS_PER_TARGET = 50
const val MAX_TOTAL_ANNOTATIONS = 300
const val MAX_NOTE_CHARS = 2000
const val MAX_QUOTE_CHARS = 2000

const val TODO_MAX_PENDING = 300
const val TODO_MAX_HISTORY = 100
const val TODO_MAX_PROJECTS = 200
const val TODO_TEXT_MAX_CHARS = 4000
const val MAX_PICKED_TODOS = TODO_MAX_PENDING
const val REJECT_TODO_GONE = "todo gone"

const val SESSION_HISTORY_PAGE = 8
const val SESSION_HISTORY_PAGE_MAX = 20
const val SESSION_HISTORY_BYTES = 256 * 1024
const val SESSION_TITLE_HISTORY_MAX = 50
const val SESSION_TITLE_MAX_CHARS = 120
const val HISTORY_MESSAGE_MAX_CHARS = 4000
const val HISTORY_QUESTION_MAX_CHARS = 1000
const val HISTORY_OPTION_MAX_CHARS = 500
const val HISTORY_INPUT_MAX_CHARS = 2000
const val HISTORY_PICTURES_MAX = 12
const val HISTORY_THUMB_MAX_BYTES = 6 * 1024

const val PUBLISH_RATE_PER_SEC = 6.0
const val PUBLISH_BURST = 10.0
const val WATCH_MIN_INTERVAL_MS = 2_000L
const val WATCH_FRAME_MAX_BYTES = 8 * 1024
const val MAX_LIVE_WATCH_PER_PHONE = 2
const val MAX_FOLLOW = 5
const val KEEPALIVE_SECS = 30
const val PUSH_FALLBACK_SECS = 3
const val HANDLE_REFRESH_DAYS = 90
const val PAIR_TICKET_SECS = 300
const val PAIR_DONE_TIMEOUT_SECS = 120
const val CLOCK_SKEW_MS = 5 * 60 * 1000L
const val DEDUP_WINDOW_COUNT = 8192
const val DEDUP_WINDOW_SECS = 12 * 60
const val JOURNAL_MAX_ENTRIES = 5000
const val JOURNAL_MAX_AGE_DAYS = 30
const val PUSH_MAX_AGE_MS = 60 * 60 * 1000L
const val PUSH_PREVIEW_MAX_CHARS = 100
const val PUSH_SESSION_MAX_CHARS = 60

fun topicPair(user: String, ticketId: String) = "ah/$user/p/$ticketId"
fun topicDown(user: String, phoneId: String) = "ah/$user/d/$phoneId"
fun topicUp(user: String, macId: String) = "ah/$user/u/$macId"
fun topicPresence(user: String, deviceId: String) = "ah/$user/s/$deviceId"
fun topicPresenceFilter(user: String) = topicPresence(user, "+")
fun topicTest(user: String, id: String) = "ah/$user/t/$id"

fun presenceDevice(user: String, topic: String): String? {
    val prefix = topicPresence(user, "")
    if (!topic.startsWith(prefix)) return null
    return topic.substring(prefix.length).takeIf { it.isNotEmpty() && '/' !in it }
}

fun isValidBrokerUser(user: String): Boolean =
    user.length in 1..64 && user.all { it in '0'..'9' || it in 'A'..'Z' || it in 'a'..'z' }
