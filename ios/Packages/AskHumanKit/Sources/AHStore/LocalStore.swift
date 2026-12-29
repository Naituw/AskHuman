import Foundation
import AHProtocol

/// A directory of JSON files, one per key.
public final class JSONDirectory<Value: Codable & Sendable>: @unchecked Sendable {
    public let url: URL
    private let lock = NSLock()

    public init(url: URL) { self.url = url }

    private func file(_ key: String) -> URL {
        url.appendingPathComponent(Bytes.b64u(Data(key.utf8)) + ".json")
    }

    public func load(_ key: String) -> Value? {
        lock.lock(); defer { lock.unlock() }
        guard let data = try? Data(contentsOf: file(key)) else { return nil }
        return try? JSONDecoder().decode(Value.self, from: data)
    }

    public func all() -> [Value] {
        lock.lock(); defer { lock.unlock() }
        let files = (try? FileManager.default.contentsOfDirectory(at: url, includingPropertiesForKeys: nil)) ?? []
        return files.filter { $0.pathExtension == "json" }.compactMap {
            (try? Data(contentsOf: $0)).flatMap { try? JSONDecoder().decode(Value.self, from: $0) }
        }
    }

    public func save(_ value: Value, key: String) {
        lock.lock(); defer { lock.unlock() }
        guard let data = try? JSONEncoder().encode(value) else { return }
        try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        try? data.write(to: file(key), options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
    }

    public func remove(_ key: String) {
        lock.lock(); defer { lock.unlock() }
        try? FileManager.default.removeItem(at: file(key))
    }

    public func removeAll() {
        lock.lock(); defer { lock.unlock() }
        try? FileManager.default.removeItem(at: url)
    }
}

/// App data on disk (Application Support): the request cache, drafts, local history, the outbox
/// and small per-Mac notes. All of it is replaceable; losing it never loses a pairing.
public final class LocalStore: @unchecked Sendable {
    public static let historyLimit = 500
    public static let historyMaxAge: TimeInterval = 90 * 24 * 3600
    /// How many sessions' title histories are kept (the most recently told ones).
    public static let titleTimelineLimit = 300
    /// Maximum cached todo projects kept for offline AppIntents picker resolution.
    public static let cachedTodoProjectLimit = 200

    public let root: URL
    private let requests: JSONDirectory<CachedRequest>
    private let drafts: JSONDirectory<Draft>
    private let outbox: JSONDirectory<OutboxItem>
    private let metas: JSONDirectory<MacMeta>
    private let historyFile: JSONFile<[HistoryEntry]>
    private let titleTimelinesFile: JSONFile<[SavedTitleTimeline]>
    private let trafficFile: JSONFile<TrafficStats>
    private let trafficLedgerFile: JSONFile<TrafficLedger>
    private let phoneTrafficFile: JSONFile<[String: TrafficStats]>
    private let todoProjectsCacheFile: JSONFile<[CachedTodoProject]>
    private let focusFilterFile: JSONFile<FocusFilterState>
    private let lock = NSLock()
    private let ioQueue = DispatchQueue(label: "com.askhuman.localstore.io", qos: .utility)
    private var draftCache: [String: Draft] = [:]
    private var draftAbsentKeys: Set<String> = []
    private var draftExistingFiles: Set<String>?
    private var draftGeneration: [String: UInt64] = [:]
    private var cachedHistory: [HistoryEntry]?
    private var cachedTitleTimelines: [SavedTitleTimeline]?
    private var cachedTrafficLedger: TrafficLedger?
    private var cachedTodoProjectsList: [CachedTodoProject]?
    private var cachedFocusFilterState: FocusFilterState??

    public init(root: URL) {
        self.root = root
        requests = JSONDirectory(url: root.appendingPathComponent("requests", isDirectory: true))
        drafts = JSONDirectory(url: root.appendingPathComponent("drafts", isDirectory: true))
        outbox = JSONDirectory(url: root.appendingPathComponent("outbox", isDirectory: true))
        metas = JSONDirectory(url: root.appendingPathComponent("macs", isDirectory: true))
        historyFile = JSONFile(url: root.appendingPathComponent("history.json"))
        titleTimelinesFile = JSONFile(url: root.appendingPathComponent("title-timelines.json"))
        trafficFile = JSONFile(url: root.appendingPathComponent("traffic.json"))
        trafficLedgerFile = JSONFile(url: root.appendingPathComponent("traffic-ledger.json"))
        phoneTrafficFile = JSONFile(url: root.appendingPathComponent("phone-traffic.json"))
        todoProjectsCacheFile = JSONFile(url: root.appendingPathComponent("todo-projects-cache.json"))
        focusFilterFile = JSONFile(url: root.appendingPathComponent("focus-filter.json"))
    }

    // MARK: request cache

    public func cachedRequests() -> [CachedRequest] { requests.all() }
    public func saveRequest(_ item: CachedRequest) { requests.save(item, key: item.id) }
    public func removeRequest(macId: String, requestId: String) { requests.remove(CachedRequest.key(macId, requestId)) }

    // MARK: drafts

    private func draftFileName(_ key: String) -> String {
        Bytes.b64u(Data(key.utf8)) + ".json"
    }

    private func ensureDraftIndexLocked() -> Set<String> {
        if let existing = draftExistingFiles { return existing }
        let files = (try? FileManager.default.contentsOfDirectory(atPath: drafts.url.path)) ?? []
        let set = Set(files.filter { $0.hasSuffix(".json") })
        draftExistingFiles = set
        return set
    }

    /// O(1) in-memory draft presence check so SwiftUI list rendering never performs synchronous disk I/O.
    public func hasDraft(key: String) -> Bool {
        lock.lock()
        if let cached = draftCache[key] {
            lock.unlock()
            return !cached.isEmpty
        }
        if draftAbsentKeys.contains(key) {
            lock.unlock()
            return false
        }
        let existing = ensureDraftIndexLocked()
        if !existing.contains(draftFileName(key)) {
            draftAbsentKeys.insert(key)
            lock.unlock()
            return false
        }
        lock.unlock()
        return draft(key: key)?.isEmpty == false
    }

    public func draft(key: String) -> Draft? {
        lock.lock()
        if let cached = draftCache[key] {
            lock.unlock()
            return cached
        }
        if draftAbsentKeys.contains(key) {
            lock.unlock()
            return nil
        }
        let existing = ensureDraftIndexLocked()
        if !existing.contains(draftFileName(key)) {
            draftAbsentKeys.insert(key)
            lock.unlock()
            return nil
        }
        let genBeforeLoad = draftGeneration[key] ?? 0
        lock.unlock()
        let loaded = drafts.load(key)
        lock.lock()
        // If a write or removal happened while reading from disk, keep the newer in-memory state.
        if (draftGeneration[key] ?? 0) != genBeforeLoad {
            let current = draftCache[key]
            lock.unlock()
            return current
        }
        if let loaded {
            draftCache[key] = loaded
            draftAbsentKeys.remove(key)
        } else {
            draftAbsentKeys.insert(key)
        }
        lock.unlock()
        return loaded
    }

    public func saveDraft(_ draft: Draft, key: String) {
        saveDraftInBackground(draft, key: key)
        flushDrafts()
    }

    /// Updates the in-memory draft cache synchronously for immediate read-your-own-writes consistency,
    /// then persists the atomic JSON file off the main thread in exact cache-mutation order.
    public func saveDraftInBackground(_ draft: Draft, key: String) {
        if draft.isEmpty {
            removeDraftInBackground(key: key)
            return
        }
        lock.lock()
        draftCache[key] = draft
        draftAbsentKeys.remove(key)
        draftExistingFiles?.insert(draftFileName(key))
        let gen = (draftGeneration[key] ?? 0) &+ 1
        draftGeneration[key] = gen
        // Enqueue while holding `lock` so serial ioQueue submission order matches cache mutation order.
        ioQueue.async { [self, drafts] in
            self.lock.lock()
            let current = self.draftGeneration[key] == gen
            self.lock.unlock()
            guard current else { return }
            drafts.save(draft, key: key)
        }
        lock.unlock()
    }

    public func removeDraft(key: String) {
        removeDraftInBackground(key: key)
        flushDrafts()
    }

    public func removeDraftInBackground(key: String) {
        let filesDir = draftFiles(key: key)
        // Atomically move any existing attachment directory aside synchronously (O(1) rename) so
        // asynchronous cleanup on `ioQueue` can never delete attachments created for a newer draft.
        let trashedFilesDir: URL?
        let trashCandidate = filesDir.deletingLastPathComponent()
            .appendingPathComponent(".trash-\(UUID().uuidString)", isDirectory: true)
        if (try? FileManager.default.moveItem(at: filesDir, to: trashCandidate)) != nil {
            trashedFilesDir = trashCandidate
        } else {
            trashedFilesDir = nil
        }
        lock.lock()
        draftCache.removeValue(forKey: key)
        draftAbsentKeys.insert(key)
        draftExistingFiles?.remove(draftFileName(key))
        let gen = (draftGeneration[key] ?? 0) &+ 1
        draftGeneration[key] = gen
        // Enqueue while holding `lock` so removals execute strictly after any earlier queued saves,
        // and skip JSON removal if a newer save superseded this removal.
        ioQueue.async { [self, drafts] in
            if let trashedFilesDir {
                try? FileManager.default.removeItem(at: trashedFilesDir)
            }
            self.lock.lock()
            let current = self.draftGeneration[key] == gen
            self.lock.unlock()
            guard current else { return }
            drafts.remove(key)
        }
        lock.unlock()
    }

    /// Blocks until every previously enqueued background draft save or removal has finished on disk.
    public func flushDrafts() {
        ioQueue.sync {}
    }

    /// Directory for the attachments of a draft.
    public func draftFiles(key: String) -> URL {
        root.appendingPathComponent("draft-files", isDirectory: true)
            .appendingPathComponent(Bytes.b64u(Data(key.utf8)), isDirectory: true)
    }

    // MARK: outbox

    public func outboxItems() -> [OutboxItem] {
        outbox.all().sorted { $0.createdAt < $1.createdAt }
    }
    public func saveOutbox(_ item: OutboxItem) { outbox.save(item, key: item.clientMsgId) }
    public func removeOutbox(_ clientMsgId: String) { outbox.remove(clientMsgId) }

    // MARK: per-Mac notes

    public func meta(macId: String) -> MacMeta { metas.load(macId) ?? MacMeta() }
    public func saveMeta(_ meta: MacMeta, macId: String) { metas.save(meta, key: macId) }

    /// Forgets everything stored for a Mac (it was unpaired).
    public func forget(macId: String) {
        for item in requests.all() where item.macId == macId { removeRequest(macId: item.macId, requestId: item.requestId) }
        for item in outbox.all() where item.macId == macId { removeOutbox(item.clientMsgId) }
        metas.remove(macId)
        lock.lock()
        let current = cachedHistory ?? historyFile.load() ?? []
        let kept = current.filter { $0.macId != macId }
        saveHistory(kept)
        lock.unlock()
        removeTitleTimelines { $0.macId == macId }
        forgetCachedTodoProjects(macId: macId)
        forgetFocusFilterDevice(macId: macId)
    }

    // MARK: history

    public func history() -> [HistoryEntry] {
        lock.lock(); defer { lock.unlock() }
        if let cachedHistory { return cachedHistory }
        let loaded = (historyFile.load() ?? []).sorted { $0.finishedAt > $1.finishedAt }
        cachedHistory = loaded
        return loaded
    }

    public func appendHistory(_ entry: HistoryEntry, now: Date = Date()) {
        _ = appendHistory([entry], now: now, keepCacheOnWriteFailure: true)
    }

    @discardableResult
    public func appendHistory(_ entries: [HistoryEntry], now: Date = Date()) -> Bool {
        appendHistory(entries, now: now, keepCacheOnWriteFailure: false)
    }

    private func appendHistory(_ entries: [HistoryEntry], now: Date, keepCacheOnWriteFailure: Bool) -> Bool {
        let ids = Set(entries.map(\.id))
        lock.lock(); defer { lock.unlock() }
        var all = (cachedHistory ?? historyFile.load() ?? []).filter { !ids.contains($0.id) }
        all.append(contentsOf: entries)
        return saveHistory(Self.prune(all, now: now), keepCacheOnWriteFailure: keepCacheOnWriteFailure)
    }

    public func removeHistory(id: String) {
        lock.lock(); defer { lock.unlock() }
        saveHistory((cachedHistory ?? historyFile.load() ?? []).filter { $0.id != id })
    }

    public func clearHistory() {
        lock.lock()
        saveHistory([])
        lock.unlock()
        removeTitleTimelines { _ in true }
    }

    #if DEBUG
    private var historyWrites = 0
    package var historyWriteCount: Int { lock.withLock { historyWrites } }
    #endif

    /// Caller holds the store lock through the atomic replacement.
    @discardableResult
    private func saveHistory(_ entries: [HistoryEntry], keepCacheOnWriteFailure: Bool = true) -> Bool {
        let saved = historyFile.save(entries)
        if saved || keepCacheOnWriteFailure { cachedHistory = entries }
        #if DEBUG
        if saved { historyWrites += 1 }
        #endif
        return saved
    }

    // MARK: title timelines (docs/specs/session-title-sync.md §7.5)

    /// The key a session's timeline is kept under: the Mac that told it and the Agent session (`{kind}:{sessionId}`).
    public static func titleTimelineKey(macId: String, agentKey: String) -> String { macId + "|" + agentKey }

    /// The titles each session has had, as the Macs last said them, by `titleTimelineKey`. Cleared with the history.
    public func titleTimelines() -> [String: [SessionTitleChange]] {
        lock.lock(); defer { lock.unlock() }
        let saved = loadedTitleTimelinesLocked()
        return Dictionary(saved.map { ($0.key, $0.changes) }, uniquingKeysWith: { first, _ in first })
    }

    /// Keeps what a Mac said of one session's titles in place of what was kept; the newest `titleTimelineLimit` sessions
    /// stay and those older than the history's age go. Returns whether anything changed (the same list again is not a
    /// change, so a page that repeats it costs no write).
    @discardableResult
    public func saveTitleTimeline(
        _ changes: [SessionTitleChange], macId: String, agentKey: String, now: Date = Date()
    ) -> Bool {
        let key = Self.titleTimelineKey(macId: macId, agentKey: agentKey)
        lock.lock()
        var saved = loadedTitleTimelinesLocked()
        if let existing = saved.first(where: { $0.key == key }), existing.changes == changes {
            lock.unlock()
            return false
        }
        saved.removeAll { $0.key == key }
        saved.append(SavedTitleTimeline(key: key, macId: macId, savedAt: now, changes: changes))
        let kept = Self.pruneTitleTimelines(saved, now: now)
        cachedTitleTimelines = kept
        let snapshot = kept
        lock.unlock()
        titleTimelinesFile.save(snapshot)
        return true
    }

    private func removeTitleTimelines(where drop: (SavedTitleTimeline) -> Bool) {
        lock.lock()
        let saved = loadedTitleTimelinesLocked()
        let kept = saved.filter { !drop($0) }
        guard kept.count != saved.count else {
            lock.unlock()
            return
        }
        cachedTitleTimelines = kept
        lock.unlock()
        if kept.isEmpty { titleTimelinesFile.remove() } else { titleTimelinesFile.save(kept) }
    }

    private func loadedTitleTimelinesLocked() -> [SavedTitleTimeline] {
        if let cachedTitleTimelines { return cachedTitleTimelines }
        let loaded = titleTimelinesFile.load() ?? []
        cachedTitleTimelines = loaded
        return loaded
    }

    static func pruneTitleTimelines(_ saved: [SavedTitleTimeline], now: Date) -> [SavedTitleTimeline] {
        let fresh = saved.filter { now.timeIntervalSince($0.savedAt) <= historyMaxAge }
        return Array(fresh.sorted { $0.savedAt > $1.savedAt }.prefix(titleTimelineLimit))
    }

    static func prune(_ entries: [HistoryEntry], now: Date) -> [HistoryEntry] {
        let fresh = entries.filter { now.timeIntervalSince($0.finishedAt) <= historyMaxAge }
        let sorted = fresh.sorted { $0.finishedAt > $1.finishedAt }
        return Array(sorted.prefix(historyLimit))
    }

    // MARK: traffic

    public func traffic(month: String, broker: String? = nil, phoneId: String? = nil) -> TrafficStats {
        lock.lock(); defer { lock.unlock() }
        if let broker {
            let ledger = cachedTrafficLedger ?? trafficLedgerFile.load()
            if cachedTrafficLedger == nil, let ledger { cachedTrafficLedger = ledger }
            if let ledger, let owner = phoneId ?? ledger.localPhoneId,
               let record = ledger.records.first(where: { $0.broker == broker && $0.month == month && $0.kind == "phone" && $0.macId == owner }) {
                return TrafficStats(month: month, sentBytes: record.bytesOut, receivedBytes: record.bytesIn,
                                    sentMessages: record.msgsOut, receivedMessages: record.msgsIn)
            }
            if let phoneId, let previousOwner = ledger?.localPhoneId, previousOwner != phoneId {
                return TrafficStats(month: month)
            }
            let saved = phoneTrafficFile.load() ?? [:]
            if let stats = saved[broker + "|" + month] { return stats }
            if !saved.isEmpty { return TrafficStats(month: month) }
        }
        if let stats = trafficFile.load(), stats.month == month { return stats }
        return TrafficStats(month: month)
    }

    @discardableResult
    public func saveTraffic(_ stats: TrafficStats, broker: String? = nil) -> Bool {
        lock.lock(); defer { lock.unlock() }
        guard let broker else { return trafficFile.save(stats) }
        var saved = phoneTrafficFile.load() ?? [:]
        saved[broker + "|" + stats.month] = stats
        return phoneTrafficFile.save(saved)
    }

    public func trafficLedger() -> TrafficLedger {
        lock.lock(); defer { lock.unlock() }
        if let cachedTrafficLedger { return cachedTrafficLedger }
        let loaded = trafficLedgerFile.load() ?? TrafficLedger()
        cachedTrafficLedger = loaded
        return loaded
    }

    /// Updates the in-memory traffic ledger without performing an atomic disk fsync on every packet.
    public func setTrafficLedgerInMemory(_ ledger: TrafficLedger) {
        lock.lock(); defer { lock.unlock() }
        cachedTrafficLedger = ledger
    }

    @discardableResult
    public func saveTrafficLedger(_ ledger: TrafficLedger) -> Bool {
        lock.lock(); defer { lock.unlock() }
        cachedTrafficLedger = ledger
        return trafficLedgerFile.save(ledger)
    }

    // MARK: cached todo projects (AppIntents offline picker)

    public func cachedTodoProjects() -> [CachedTodoProject] {
        lock.lock(); defer { lock.unlock() }
        if let cachedTodoProjectsList { return cachedTodoProjectsList }
        let loaded = todoProjectsCacheFile.load() ?? []
        cachedTodoProjectsList = loaded
        return loaded
    }

    @discardableResult
    public func saveCachedTodoProjects(_ projects: [CachedTodoProject]) -> Bool {
        let sorted = Self.sortCachedTodoProjects(projects)
        lock.lock()
        cachedTodoProjectsList = sorted
        lock.unlock()
        if sorted.isEmpty {
            todoProjectsCacheFile.remove()
            return true
        }
        return todoProjectsCacheFile.save(sorted)
    }

    /// Merges a fresh `todo.projects` reply into the lightweight offline cache.
    public func mergeTodoProjects(
        _ reply: TodoProjects, macId: String, macName: String, now: Date = Date()
    ) {
        let isICloud = reply.mode == "icloud"
        lock.lock()
        var current = cachedTodoProjectsList ?? todoProjectsCacheFile.load() ?? []
        // Remove previous non-iCloud entries for this Mac so renamed/deleted local projects disappear.
        current.removeAll { !$0.viaICloud && $0.macId == macId }
        var byId = Dictionary(current.map { ($0.id, $0) }, uniquingKeysWith: { _, newer in newer })
        for row in reply.projects {
            if !isICloud && row.scope == "cloudOnly" { continue }
            let isOnlyLocal = row.scope == "localOnly" || row.scope == "local"
            let repo = (isICloud && !isOnlyLocal) ? row.repo?.trimmingCharacters(in: .whitespacesAndNewlines) : nil
            let normalizedRepo = (repo?.isEmpty == false) ? repo : nil
            let entry = CachedTodoProject(
                macId: macId, macName: macName, projectId: row.id, name: row.name,
                hint: row.hint, icloudRepo: normalizedRepo, pending: row.pending, updatedAt: now
            )
            byId[entry.id] = entry
        }
        let sorted = Self.sortCachedTodoProjects(Array(byId.values))
        let changed = sorted != cachedTodoProjectsList
        cachedTodoProjectsList = sorted
        lock.unlock()
        if changed {
            if sorted.isEmpty { todoProjectsCacheFile.remove() } else { todoProjectsCacheFile.save(sorted) }
        }
    }

    private func forgetCachedTodoProjects(macId: String) {
        lock.lock()
        let current = cachedTodoProjectsList ?? todoProjectsCacheFile.load() ?? []
        // Drop every entry anchored to the forgotten Mac, including iCloud entries whose cached
        // `macId`/`macName`/`projectId` pointed to it; remaining online iCloud Macs repopulate on sync.
        let kept = current.filter { $0.macId != macId }
        guard kept.count != current.count else {
            lock.unlock()
            return
        }
        cachedTodoProjectsList = kept
        lock.unlock()
        if kept.isEmpty { todoProjectsCacheFile.remove() } else { todoProjectsCacheFile.save(kept) }
    }

    private static func sortCachedTodoProjects(_ projects: [CachedTodoProject]) -> [CachedTodoProject] {
        Array(
            projects.sorted { lhs, rhs in
                if (lhs.pending > 0) != (rhs.pending > 0) { return lhs.pending > 0 }
                if lhs.pending != rhs.pending { return lhs.pending > rhs.pending }
                let nameCmp = lhs.name.localizedCaseInsensitiveCompare(rhs.name)
                if nameCmp != .orderedSame { return nameCmp == .orderedAscending }
                return lhs.id < rhs.id
            }.prefix(cachedTodoProjectLimit)
        )
    }

    // MARK: Focus Filter state (AfterFirstUnlock)

    public func focusFilterState() -> FocusFilterState? {
        lock.lock(); defer { lock.unlock() }
        if let cached = cachedFocusFilterState { return cached }
        let loaded = focusFilterFile.load()
        cachedFocusFilterState = .some(loaded)
        return loaded
    }

    @discardableResult
    public func saveFocusFilterState(_ state: FocusFilterState?) -> Bool {
        lock.lock()
        let effective = state?.isEmpty == true ? nil : state
        cachedFocusFilterState = .some(effective)
        lock.unlock()
        guard let effective else {
            focusFilterFile.remove()
            return true
        }
        return focusFilterFile.save(effective)
    }

    private func forgetFocusFilterDevice(macId: String) {
        lock.lock()
        let current = (cachedFocusFilterState ?? focusFilterFile.load()) ?? nil
        lock.unlock()
        guard var state = current else { return }
        var changed = false
        if state.appliedDevices.removeValue(forKey: macId) != nil { changed = true }
        if var targets = state.targetMacIds, targets.contains(macId) {
            targets.removeAll { $0 == macId }
            if targets.isEmpty {
                // Never let unpairing the last explicitly targeted Mac widen `alwaysRestoreNormal` to all remaining Macs.
                state.targetMacIds = nil
                state.alwaysRestoreNormal = false
            } else {
                state.targetMacIds = targets
            }
            changed = true
        }
        guard changed else { return }
        saveFocusFilterState(state)
    }
}

/// The titles one session has had, as a Mac last said them, kept on the phone (docs/specs/session-title-sync.md §7.5).
struct SavedTitleTimeline: Codable, Equatable, Sendable {
    var key: String
    var macId: String
    var savedAt: Date
    var changes: [SessionTitleChange]
}
