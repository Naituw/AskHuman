package com.naituw.humaninloop.store

import com.naituw.humaninloop.protocol.MAX_ASSET_BYTES
import com.naituw.humaninloop.protocol.PushPlain
import com.naituw.humaninloop.protocol.SESSION_TITLE_HISTORY_MAX
import com.naituw.humaninloop.protocol.SessionTitleChange
import com.naituw.humaninloop.protocol.decodeBase64Url
import com.naituw.humaninloop.protocol.encodeBase64Url
import com.naituw.humaninloop.protocol.sha256Hex
import kotlinx.serialization.Serializable
import java.io.File
import java.nio.file.Files

private const val DAY_MS = 86_400_000L
private const val HISTORY_AGE_MS = 90 * DAY_MS
private const val HISTORY_LIMIT = 500
private const val TIMELINE_LIMIT = 300
private const val DISPLAYED_LIMIT = 64
private const val DEFAULT_ASSET_CACHE_BYTES = 100L * 1024 * 1024

/** Synchronous operations. Call from the engine's I/O dispatcher. */
interface LocalStore {
    fun cachedRequests(macId: String? = null): List<CachedRequest>
    fun saveRequest(item: CachedRequest)
    fun removeRequest(macId: String, requestId: String)

    fun draft(macId: String, requestId: String): Draft?
    fun saveDraft(macId: String, requestId: String, draft: Draft)
    fun removeDraft(macId: String, requestId: String)
    fun saveDraftAttachment(macId: String, requestId: String, localName: String, bytes: ByteArray)
    fun draftAttachment(macId: String, requestId: String, localName: String): ByteArray?
    fun removeDraftAttachment(macId: String, requestId: String, localName: String)

    fun outboxItems(macId: String? = null): List<OutboxItem>
    fun saveOutbox(item: OutboxItem)
    fun removeOutbox(clientMsgId: String)
    fun meta(macId: String): MacMeta
    fun saveMeta(macId: String, meta: MacMeta)
    fun forget(macId: String)

    fun history(): List<HistoryEntry>
    fun searchHistory(query: String): List<HistoryEntry>
    fun appendHistory(entry: HistoryEntry) = appendHistory(listOf(entry))
    fun appendHistory(entries: List<HistoryEntry>)
    fun removeHistory(id: String)
    fun clearHistory()
    fun titleTimelines(): List<SavedTitleTimeline>
    fun saveTitleTimeline(macId: String, agentKey: String, changes: List<SessionTitleChange>): Boolean

    fun trafficLedger(): TrafficLedger
    fun saveTrafficLedger(ledger: TrafficLedger)
    var preferences: UserPreferences

    /** Non-mutating check against seen events and 24h resolved tombstones (for pre-post inspection). */
    fun checkPush(macId: String, plain: PushPlain, collapseId: String?, nowMs: Long): PushDisposition
    /** Checks and records the authenticated event in one transaction across both transports. */
    fun recordPush(macId: String, plain: PushPlain, collapseId: String?, nowMs: Long): PushDisposition
    fun markResolved(macId: String, requestId: String)
    fun isResolved(macId: String, requestId: String): Boolean
    fun setDisplayed(macId: String, requestId: String, displayed: Boolean)
    fun displayedRequestIds(macId: String): List<String>
    fun displayedForHello(macId: String): DisplayedRequests {
        val ids = displayedRequestIds(macId)
        return DisplayedRequests(ids.take(DISPLAYED_LIMIT), ids.size > DISPLAYED_LIMIT)
    }

    fun saveAsset(key: AssetKey, bytes: ByteArray, sha256: String? = null): Boolean
    fun asset(key: AssetKey, sha256: String? = null): ByteArray?
    fun saveHtmlBlockMap(macId: String, assetId: String, map: ByteArray) = Unit
    fun htmlBlockMaps(macId: String): List<Pair<String, ByteArray>> = emptyList()
    fun clearAssets()
}

class InMemoryLocalStore(
    assetCacheBytes: Long = DEFAULT_ASSET_CACHE_BYTES,
    nowMs: () -> Long = System::currentTimeMillis,
) : LocalStore by Store(StoreFiles(null), assetCacheBytes, nowMs)

class AtomicJsonLocalStore(
    baseDir: File,
    assetCacheBytes: Long = DEFAULT_ASSET_CACHE_BYTES,
    nowMs: () -> Long = System::currentTimeMillis,
) : LocalStore by Store(StoreFiles(baseDir), assetCacheBytes, nowMs)

// Only fixed directory names and digests of opaque remote IDs enter file paths.
private fun pathKey(value: String) = sha256Hex(value.encodeToByteArray())

private class StoreFiles(private val root: File?) {
    private val memory = mutableMapOf<String, ByteArray>()

    fun read(path: String): ByteArray? {
        if (root == null) return memory[path]?.copyOf()
        val file = File(root, path)
        return if (Files.notExists(file.toPath())) null else file.readBytes()
    }

    fun write(path: String, bytes: ByteArray) {
        if (root == null) memory[path] = bytes.copyOf() else File(root, path).writeAtomically(bytes)
    }

    fun remove(path: String) {
        if (root == null) memory.remove(path) else Files.deleteIfExists(File(root, path).toPath())
    }

    fun removeTree(path: String) {
        if (root == null) {
            memory.keys.removeAll { it.startsWith("$path/") }
        } else {
            val directory = File(root, path)
            directory.walkBottomUp().forEach { Files.deleteIfExists(it.toPath()) }
        }
    }

    inline fun <reified T> load(path: String): T? =
        read(path)?.let { storeJson.decodeFromString<T>(it.decodeToString()) }

    inline fun <reified T> save(path: String, value: T) =
        write(path, storeJson.encodeToString(value).encodeToByteArray())

    inline fun <reified T> all(path: String): List<T> {
        val paths = if (root == null) {
            memory.keys.filter { it.startsWith("$path/") }
        } else {
            File(root, path).walkTopDown().filter { it.extension == "json" }
                .map { it.relativeTo(root).invariantSeparatorsPath }.toList()
        }
        return paths.mapNotNull { load<T>(it) }
    }
}

private class Store(
    private val files: StoreFiles,
    private val assetCacheBytes: Long,
    private val nowMs: () -> Long,
) : LocalStore {
    private fun requestKey(macId: String, requestId: String) = "${pathKey(macId)}/${pathKey(requestId)}"
    private fun draftPath(macId: String, requestId: String) = "drafts/${requestKey(macId, requestId)}.json"
    private fun attachmentDir(macId: String, requestId: String) = "draft-files/${requestKey(macId, requestId)}"

    @Synchronized
    override fun cachedRequests(macId: String?): List<CachedRequest> =
        files.all(if (macId == null) "requests" else "requests/${pathKey(macId)}")

    @Synchronized
    override fun saveRequest(item: CachedRequest) =
        files.save("requests/${requestKey(item.macId, item.requestId)}.json", item)

    @Synchronized
    override fun removeRequest(macId: String, requestId: String) =
        files.remove("requests/${requestKey(macId, requestId)}.json")

    @Synchronized
    override fun draft(macId: String, requestId: String): Draft? = files.load(draftPath(macId, requestId))

    @Synchronized
    override fun saveDraft(macId: String, requestId: String, draft: Draft) {
        if (draft.isEmpty) removeDraft(macId, requestId) else files.save(draftPath(macId, requestId), draft)
    }

    @Synchronized
    override fun removeDraft(macId: String, requestId: String) {
        files.remove(draftPath(macId, requestId))
        files.removeTree(attachmentDir(macId, requestId))
    }

    @Synchronized
    override fun saveDraftAttachment(macId: String, requestId: String, localName: String, bytes: ByteArray) =
        files.write("${attachmentDir(macId, requestId)}/${pathKey(localName)}", bytes)

    @Synchronized
    override fun draftAttachment(macId: String, requestId: String, localName: String): ByteArray? =
        files.read("${attachmentDir(macId, requestId)}/${pathKey(localName)}")

    @Synchronized
    override fun removeDraftAttachment(macId: String, requestId: String, localName: String) =
        files.remove("${attachmentDir(macId, requestId)}/${pathKey(localName)}")

    @Synchronized
    override fun outboxItems(macId: String?): List<OutboxItem> =
        files.all<OutboxItem>("outbox").filter { macId == null || it.macId == macId }.sortedBy { it.createdAtMs }

    @Synchronized
    override fun saveOutbox(item: OutboxItem) = files.save("outbox/${pathKey(item.clientMsgId)}.json", item)

    @Synchronized
    override fun removeOutbox(clientMsgId: String) = files.remove("outbox/${pathKey(clientMsgId)}.json")

    @Synchronized
    override fun meta(macId: String): MacMeta = files.load<MacMeta>("macs/${pathKey(macId)}.json") ?: MacMeta()

    @Synchronized
    override fun saveMeta(macId: String, meta: MacMeta) = files.save("macs/${pathKey(macId)}.json", meta)

    @Synchronized
    override fun forget(macId: String) {
        val id = pathKey(macId)
        files.removeTree("requests/$id")
        files.removeTree("drafts/$id")
        files.removeTree("draft-files/$id")
        files.remove("macs/$id.json")
        files.remove("notifications/$id.json")
        outboxItems(macId).forEach { removeOutbox(it.clientMsgId) }
        files.save("history.json", history().filterNot { it.macId == macId })
        files.save("titles.json", titleTimelines().filterNot { it.macId == macId })
        files.save("assets.json", assets().filterNot { it.key.macId == macId })
        files.removeTree("assets/$id")
        files.remove("html-maps/$id.json")
    }

    @Synchronized
    override fun history(): List<HistoryEntry> {
        val entries = files.load<List<HistoryEntry>>("history.json").orEmpty()
        val cutoff = nowMs() - HISTORY_AGE_MS
        val kept = entries.takeWhile { it.finishedAtMs >= cutoff }
        if (kept.size != entries.size) files.save("history.json", kept)
        return kept
    }

    @Synchronized
    override fun appendHistory(entries: List<HistoryEntry>) {
        val cutoff = nowMs() - HISTORY_AGE_MS
        val kept = (entries + history()).distinctBy { it.id }.filter { it.finishedAtMs >= cutoff }
            .sortedByDescending { it.finishedAtMs }.take(HISTORY_LIMIT)
        files.save("history.json", kept)
    }

    @Synchronized
    override fun searchHistory(query: String): List<HistoryEntry> {
        val text = query.trim()
        if (text.isEmpty()) return history()
        val titles = titleTimelines().associateBy { it.macId to it.agentKey }
        fun String?.matches() = this?.contains(text, ignoreCase = true) == true
        return history().filter { entry ->
            val request = entry.request
            val ask = request.ask
            val confirm = request.confirm
            request.sessionTitle.matches() || request.agent.label.matches() || request.project.name.matches() ||
                entry.macName.matches() || ask?.message?.text.matches() ||
                ask?.questions?.any { q -> q.text.matches() || q.options.any { it.text.matches() } } == true ||
                confirm?.title.matches() || confirm?.detail?.bodyMd.matches() || confirm?.detail?.summary.matches() ||
                entry.confirmInput.matches() || entry.confirmChoice.matches() || entry.answers.any { it.text.matches() } ||
                entry.annotations.any { it.quote.matches() || it.note.matches() } ||
                titles[entry.macId to request.agentKey]?.changes?.any { it.title.matches() } == true
        }
    }

    @Synchronized
    override fun removeHistory(id: String) = files.save("history.json", history().filterNot { it.id == id })

    @Synchronized
    override fun clearHistory() {
        files.remove("history.json")
        files.remove("titles.json")
    }

    @Synchronized
    override fun titleTimelines(): List<SavedTitleTimeline> {
        val timelines = files.load<List<SavedTitleTimeline>>("titles.json").orEmpty()
        val cutoff = nowMs() - HISTORY_AGE_MS
        val kept = timelines.filter { it.savedAtMs >= cutoff }
        if (kept.size != timelines.size) files.save("titles.json", kept)
        return kept
    }

    @Synchronized
    override fun saveTitleTimeline(macId: String, agentKey: String, changes: List<SessionTitleChange>): Boolean {
        val timelines = titleTimelines()
        val old = timelines.find { it.macId == macId && it.agentKey == agentKey }
        val latest = changes.takeLast(SESSION_TITLE_HISTORY_MAX)
        if (old?.changes == latest) return false
        val next = SavedTitleTimeline(macId, agentKey, latest, nowMs())
        files.save("titles.json", (listOf(next) + timelines.filterNot { it == old }).take(TIMELINE_LIMIT))
        return true
    }

    @Synchronized
    override fun trafficLedger(): TrafficLedger = files.load<TrafficLedger>("traffic.json") ?: TrafficLedger()

    @Synchronized
    override fun saveTrafficLedger(ledger: TrafficLedger) = files.save("traffic.json", ledger)

    // The process shares a single store. Traffic accounting reads these values on every frame.
    @get:Synchronized
    override var preferences: UserPreferences = files.load<UserPreferences>("preferences.json") ?: UserPreferences()
        @Synchronized set(value) {
            files.save("preferences.json", value)
            field = value
        }

    private fun notifications(macId: String, now: Long): NotificationState {
        val path = "notifications/${pathKey(macId)}.json"
        val state = files.load<NotificationState>(path) ?: return NotificationState()
        val cutoff = now - DAY_MS
        return state.copy(
            seen = state.seen.filterValues { it > cutoff },
            resolved = state.resolved.filterValues { it > cutoff },
        )
    }

    private fun saveNotifications(macId: String, state: NotificationState) =
        files.save("notifications/${pathKey(macId)}.json", state)

    private fun pushEventKey(plain: PushPlain, collapseId: String?): String =
        plain.eid?.let { "eid:$it" } ?: run {
            val collapse = collapseId ?: plain.rid?.let { "rq-$it" }
            storeJson.encodeToString(listOf(collapse, plain.k, plain.ts.toString()))
        }

    @Synchronized
    override fun checkPush(macId: String, plain: PushPlain, collapseId: String?, nowMs: Long): PushDisposition {
        val current = notifications(macId, nowMs)
        val event = pushEventKey(plain, collapseId)
        if (event in current.seen) return PushDisposition.DUPLICATE
        val rid = plain.rid
        if (plain.k != "resolved" && rid != null && !plain.k.startsWith("follow.") && rid in current.resolved) {
            return PushDisposition.ALREADY_RESOLVED
        }
        return PushDisposition.ACCEPTED
    }

    @Synchronized
    override fun recordPush(macId: String, plain: PushPlain, collapseId: String?, nowMs: Long): PushDisposition {
        val current = notifications(macId, nowMs)
        val event = pushEventKey(plain, collapseId)
        if (event in current.seen) return PushDisposition.DUPLICATE
        val rid = plain.rid
        val seen = current.copy(seen = current.seen + (event to nowMs))
        if (plain.k == "resolved" && rid != null) {
            saveNotifications(macId, seen.resolve(rid, nowMs))
        } else {
            saveNotifications(macId, seen)
            if (rid != null && !plain.k.startsWith("follow.") && rid in current.resolved) {
                return PushDisposition.ALREADY_RESOLVED
            }
        }
        return PushDisposition.ACCEPTED
    }

    @Synchronized
    override fun markResolved(macId: String, requestId: String) {
        val now = nowMs()
        saveNotifications(macId, notifications(macId, now).resolve(requestId, now))
    }

    @Synchronized
    override fun isResolved(macId: String, requestId: String): Boolean =
        requestId in notifications(macId, nowMs()).resolved

    @Synchronized
    override fun setDisplayed(macId: String, requestId: String, displayed: Boolean) {
        val state = notifications(macId, nowMs())
        val ids = if (displayed && requestId !in state.resolved) {
            state.displayed + requestId
        } else {
            state.displayed - requestId
        }
        if (ids != state.displayed) saveNotifications(macId, state.copy(displayed = ids))
    }

    @Synchronized
    override fun displayedRequestIds(macId: String): List<String> = notifications(macId, nowMs()).displayed.toList()

    // The index is ordered most-recently-used first. Asset bytes stay out of JSON.
    private fun assets(): List<CachedAsset> = files.load<List<CachedAsset>>("assets.json").orEmpty()

    @Synchronized
    override fun saveAsset(key: AssetKey, bytes: ByteArray, sha256: String?): Boolean {
        if (bytes.size > MAX_ASSET_BYTES || bytes.size > assetCacheBytes) return false
        val digest = sha256Hex(bytes)
        if (sha256 != null && !digest.equals(sha256, ignoreCase = true)) return false
        val item = CachedAsset(key, digest, bytes.size)
        val index = assets().filterNot { it.key == key }.toMutableList()
        var total = bytes.size + index.sumOf { it.size.toLong() }
        val evicted = mutableListOf<CachedAsset>()
        while (total > assetCacheBytes) {
            val oldest = index.removeAt(index.lastIndex)
            total -= oldest.size
            evicted.add(oldest)
        }
        files.write(item.path, bytes)
        files.save("assets.json", listOf(item) + index)
        evicted.forEach { files.remove(it.path) }
        return true
    }

    @Synchronized
    override fun asset(key: AssetKey, sha256: String?): ByteArray? {
        val index = assets()
        val item = index.find { it.key == key } ?: return null
        if (sha256 != null && !item.digest.equals(sha256, ignoreCase = true)) return null
        val bytes = files.read(item.path)
        if (bytes == null || sha256Hex(bytes) != item.digest) {
            files.save("assets.json", index - item)
            files.remove(item.path)
            return null
        }
        if (index.first() != item) files.save("assets.json", listOf(item) + (index - item))
        return bytes
    }

    @Synchronized
    override fun saveHtmlBlockMap(macId: String, assetId: String, map: ByteArray) {
        val path = "html-maps/${pathKey(macId)}.json"
        val existing = files.load<List<CachedHtmlMap>>(path).orEmpty().filterNot { it.assetId == assetId }
        val next = (listOf(CachedHtmlMap(assetId, encodeBase64Url(map))) + existing).take(8)
        files.save(path, next)
    }

    @Synchronized
    override fun htmlBlockMaps(macId: String): List<Pair<String, ByteArray>> {
        val path = "html-maps/${pathKey(macId)}.json"
        return files.load<List<CachedHtmlMap>>(path).orEmpty().mapNotNull { entry ->
            try {
                entry.assetId to decodeBase64Url(entry.mapBase64)
            } catch (_: IllegalArgumentException) {
                null
            }
        }
    }

    @Synchronized
    override fun clearAssets() {
        files.remove("assets.json")
        files.removeTree("assets")
        files.removeTree("html-maps")
    }
}

@Serializable
private data class CachedHtmlMap(val assetId: String, val mapBase64: String)

@Serializable
private data class CachedAsset(val key: AssetKey, val digest: String, val size: Int) {
    val path get() = "assets/${pathKey(key.macId)}/${pathKey(storeJson.encodeToString(key))}"
}

@Serializable
private data class NotificationState(
    val seen: Map<String, Long> = emptyMap(),
    val resolved: Map<String, Long> = emptyMap(),
    val displayed: Set<String> = emptySet(),
) {
    fun resolve(requestId: String, now: Long) = copy(
        resolved = resolved + (requestId to now),
        displayed = displayed - requestId,
    )
}
