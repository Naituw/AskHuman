import XCTest
@testable import AHProtocol
@testable import AHStore

final class VaultTests: XCTestCase {
    func testPhoneIdIsCreatedOnceAndStable() {
        let secrets = MemorySecretStore()
        let first = Vault(secrets: secrets).phoneId()
        XCTAssertTrue(Bytes.isValidId(first))
        XCTAssertEqual(Vault(secrets: secrets).phoneId(), first, "a new Vault over the same keychain sees the same id")
        XCTAssertNotEqual(Vault(secrets: MemorySecretStore()).phoneId(), first)
    }

    func testPairingsRoundTripAndOrder() throws {
        let vault = Vault(secrets: MemorySecretStore())
        XCTAssertTrue(vault.pairings().isEmpty)
        let caps = Caps(newTask: true, interject: false, watch: true)
        let a = PairingRecord(
            macId: "mac-a", macName: "Home", phoneId: "p", kid: 1, m2p: Data(repeating: 1, count: 32),
            p2m: Data(repeating: 2, count: 32), pairedAt: Date(timeIntervalSince1970: 200), caps: caps
        )
        let legacy = try JSONEncoder().encode(a)
        XCTAssertFalse(String(decoding: legacy, as: UTF8.self).contains("\"direct\""))
        XCTAssertNil(try JSONDecoder().decode(PairingRecord.self, from: legacy).direct)
        var b = a
        b.direct = DirectEndpoint(port: 45210, fixedHost: "mac.example.invalid", hosts: ["fd00::1"], relayUrl: "https://relay.example.invalid")
        XCTAssertEqual(try JSONDecoder().decode(PairingRecord.self, from: JSONEncoder().encode(b)), b)
        b.macId = "mac-b"
        b.macName = "Office"
        b.pairedAt = Date(timeIntervalSince1970: 100)
        try vault.savePairing(a)
        try vault.savePairing(b)
        XCTAssertEqual(vault.pairings().map(\.macId), ["mac-b", "mac-a"], "oldest first")
        XCTAssertEqual(vault.pairing(macId: "mac-a"), a)
        XCTAssertNil(vault.pairing(macId: "nope"))

        b.alias = "Work Mac"
        try vault.savePairing(b)
        XCTAssertEqual(vault.pairing(macId: "mac-b")?.displayName, "Work Mac")
        XCTAssertEqual(vault.pairing(macId: "mac-a")?.displayName, "Home")

        vault.removePairing(macId: "mac-a")
        XCTAssertEqual(vault.pairings().map(\.macId), ["mac-b"])
    }

    func testBrokerAndPushSettings() {
        let vault = Vault(secrets: MemorySecretStore())
        XCTAssertNil(vault.broker)
        let broker = BrokerSettings(host: "b.example", port: 8883, wsPort: 8084, username: "u1", password: "pw", relayUrl: "https://r.example")
        vault.broker = broker
        XCTAssertEqual(vault.broker, broker)
        XCTAssertTrue(broker.sameAccount(as: BrokerSettings(host: "B.example", port: 1, wsPort: 2, username: "u1", password: "other", relayUrl: "")))
        XCTAssertFalse(broker.sameAccount(as: BrokerSettings(host: "b.example", port: 1, wsPort: 2, username: "u2", password: "pw", relayUrl: "")))
        XCTAssertFalse(broker.isLoopback)
        XCTAssertTrue(BrokerSettings(host: "127.0.0.1", port: 1883, wsPort: 0, username: "u", password: "", relayUrl: "").isLoopback)

        let reg = PushRegistration(handle: "h", env: "sandbox", expiresAt: 1_900_000_000, tokenDigest: "ab")
        vault.push = reg
        XCTAssertEqual(vault.push, reg)
        vault.push = nil
        XCTAssertNil(vault.push)
    }

    func testLegacyPushRegistrationBelongsOnlyToTheOriginalBrokerRelay() throws {
        let secrets = MemorySecretStore()
        let vault = Vault(secrets: secrets)
        var broker = BrokerSettings(host: "broker.example.invalid", port: 8883, wsPort: 8084,
                                    username: "user", password: "example", relayUrl: "https://a.example.invalid/Relay/")
        vault.broker = broker
        let legacy = PushRegistration(handle: "old", env: "dev", expiresAt: 1_900_000_000, tokenDigest: "digest")
        try secrets.set(JSONEncoder().encode(legacy), for: "push")
        let first = " HTTPS://A.EXAMPLE.INVALID/Relay/// "
        XCTAssertEqual(vault.pushRegistration(forRelay: first), legacy)
        XCTAssertNil(vault.pushRegistration(forRelay: first.lowercased()))
        broker.relayUrl = "https://b.example.invalid"
        vault.broker = broker
        XCTAssertNil(vault.pushRegistration(forRelay: broker.relayUrl))
        XCTAssertEqual(Vault(secrets: secrets).pushRegistration(forRelay: first), legacy)
    }

    func testPairCodeBecomesBrokerSettings() {
        let code = PairCode(v: 1, h: "h", p: 8883, w: 8084, u: "u", pw: "p", r: "https://r", m: "m", mn: "n", t: "t", ts: "s", ek: "e", x: 1)
        let settings = BrokerSettings(code: code)
        XCTAssertEqual(settings, BrokerSettings(host: "h", port: 8883, wsPort: 8084, username: "u", password: "p", relayUrl: "https://r"))
    }
}

final class LocalStoreTests: XCTestCase {
    private var root: URL!
    private var store: LocalStore!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("ah-store-\(UUID().uuidString)")
        store = LocalStore(root: root)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: root)
    }

    private func view(_ id: String) -> RequestView {
        RequestView(
            id: id, kind: "ask", createdAt: 1_700_000_000_000, agent: AgentRef(kind: "codex", label: "Codex"),
            project: ProjectRef(key: "k", name: "proj"), source: "cli", contentHash: "h",
            ask: AskView(
                isMarkdown: true, message: MessageView(text: "hi", files: []),
                questions: [QuestionView(text: "q", options: [OptionView(text: "a", recommended: false)])],
                selectOnly: false, single: false
            )
        )
    }

    private func acknowledgedNote() -> HistoryEntry {
        var request = view("note")
        request.ask?.isNote = true
        return HistoryEntry(
            id: "entry", macId: "mac", macName: "Home", request: request, outcome: .answered,
            answers: [AnswerItem(q: 0, sel: [0])], receivedAt: Date(), finishedAt: Date()
        )
    }

    func testNoteReceivedOnlyAcceptsEmptyAndWhitespaceReplies() {
        var entry = acknowledgedNote()
        XCTAssertTrue(entry.isNoteReceivedOnly)
        entry.answers[0].text = " \n\t "
        XCTAssertTrue(entry.isNoteReceivedOnly)
    }

    func testNoteReceivedOnlyExcludesReplyContent() {
        var entry = acknowledgedNote()
        for answer in [
            AnswerItem(q: 0, text: "  Reply  "), AnswerItem(q: 0, images: ["image"]), AnswerItem(q: 0, files: ["file"])
        ] {
            entry.answers = [answer]
            XCTAssertFalse(entry.isNoteReceivedOnly, "\(answer)")
        }
        entry = acknowledgedNote()
        entry.annotations = [AnnotationItem(quote: "hi", note: "Explain")]
        XCTAssertFalse(entry.isNoteReceivedOnly)
        entry.annotations = []
        entry.attachmentAnnotations = [
            .text(target: .attachment(index: 0), entries: [TextAttachmentEntry(quote: "line", note: "Review")])
        ]
        XCTAssertFalse(entry.isNoteReceivedOnly)
    }

    func testNoteReceivedOnlyRequiresLocalAnswer() {
        var entry = acknowledgedNote()
        for outcome: HistoryOutcome in [.answeredElsewhere, .cancelled, .expired, .ended] {
            entry.outcome = outcome
            XCTAssertFalse(entry.isNoteReceivedOnly, outcome.rawValue)
        }
        entry.outcome = .answered
        entry.by = "Popup"
        XCTAssertFalse(entry.isNoteReceivedOnly)
    }

    func testNoteReceivedOnlyExcludesQuestionsAndConfirmations() {
        var entry = acknowledgedNote()
        entry.request.ask?.isNote = false
        XCTAssertFalse(entry.isNoteReceivedOnly)
        entry.request.kind = "confirm"
        entry.request.ask = nil
        entry.request.confirm = ConfirmView(
            title: "Proceed?", context: [], detail: ConfirmDetailView(summary: "Continue", bodyMd: ""),
            choices: [], submitLabel: "Send", expiresAt: 1_900_000_000_000
        )
        XCTAssertFalse(entry.isNoteReceivedOnly)
    }

    func testRequestCacheRoundTrip() {
        let summary = RequestSummary(
            id: "r1", kind: "ask", project: ProjectRef(key: "k", name: "proj"), agent: AgentRef(kind: "codex", label: "Codex"),
            createdAt: 1, preview: "hi", contentHash: "h", size: 10
        )
        let item = CachedRequest(macId: "m", requestId: "r1", summary: summary, view: view("r1"), receivedAt: Date(timeIntervalSince1970: 5))
        store.saveRequest(item)
        XCTAssertEqual(store.cachedRequests(), [item])
        var read = item
        read.unread = false
        store.saveRequest(read)
        XCTAssertEqual(store.cachedRequests(), [read])
        store.removeRequest(macId: "m", requestId: "r1")
        XCTAssertTrue(store.cachedRequests().isEmpty)
    }

    /// "Remove for now" is a mark on the cached request (docs/specs/ios-offline-remove.md): it has to survive a restart, and a
    /// file written before the mark existed has to read as a request that is listed.
    func testTheRemovedForNowMarkSurvivesAndAnOldFileReadsAsListed() throws {
        let summary = RequestSummary(
            id: "r1", kind: "ask", project: ProjectRef(key: "k", name: "proj"), agent: AgentRef(kind: "codex", label: "Codex"),
            createdAt: 1, preview: "hi", contentHash: "h", size: 10
        )
        var item = CachedRequest(macId: "m", requestId: "r1", summary: summary, view: view("r1"), receivedAt: Date(timeIntervalSince1970: 5))
        XCTAssertFalse(item.removedForNow, "a request is listed until the user removes it")
        item.removedForNow = true
        store.saveRequest(item)
        XCTAssertEqual(store.cachedRequests(), [item])
        XCTAssertEqual(store.cachedRequests().first?.removedForNow, true)

        let current = try AHJSON.encoder.encode(item)
        var object = try XCTUnwrap(JSONSerialization.jsonObject(with: current) as? [String: Any])
        XCTAssertNotNil(object["removedForNow"])
        object["removedForNow"] = nil
        let old = try JSONSerialization.data(withJSONObject: object)
        let read = try AHJSON.decoder.decode(CachedRequest.self, from: old)
        XCTAssertFalse(read.removedForNow)
        XCTAssertEqual(read.summary, item.summary)
        XCTAssertEqual(read.view, item.view)
    }

    func testEmptyDraftsAreNotKept() {
        let key = "m/r1"
        store.saveDraft(Draft(answers: [DraftAnswer(selected: [1], text: "x")]), key: key)
        XCTAssertEqual(store.draft(key: key)?.answers.first?.selected, [1])
        store.saveDraft(Draft(answers: [DraftAnswer()]), key: key)
        XCTAssertNil(store.draft(key: key), "an all-empty draft deletes the stored one")
    }

    func testADraftOfOnlyNotesIsKeptWithTheirPositions() {
        let key = "m/r1"
        let notes = [
            DraftAnnotation(id: 1, start: 4, end: 11, quote: "passage", note: "why?"),
            DraftAnnotation(id: 3, start: 30, end: 42, quote: "another bit", note: "and this?"),
        ]
        store.saveDraft(Draft(answers: [DraftAnswer()], annotations: notes), key: key)
        XCTAssertEqual(store.draft(key: key)?.annotations, notes, "notes are content of the form (N8)")
        store.saveDraft(Draft(answers: [DraftAnswer()]), key: key)
        XCTAssertNil(store.draft(key: key), "without them the draft is empty again")
    }

    func testADraftWrittenBeforeNotesStillOpens() throws {
        let old = #"{"answers":[{"selected":[0],"text":"","attachments":[]}],"todoIds":["t1"],"updatedAt":0}"#
        let draft = try JSONDecoder().decode(Draft.self, from: Data(old.utf8))
        XCTAssertTrue(draft.annotations.isEmpty)
        XCTAssertEqual(draft.todoIds, ["t1"])
        XCTAssertFalse(draft.isEmpty)
    }

    func testRapidBackgroundDraftSaveRemoveSavePreservesFinalStateAndAttachments() throws {
        let key = "m/race"
        let older = Draft(answers: [DraftAnswer(text: "older")])
        let newer = Draft(answers: [DraftAnswer(text: "newer")])
        store.saveDraftInBackground(older, key: key)
        store.removeDraftInBackground(key: key)
        let filesDir = store.draftFiles(key: key)
        try FileManager.default.createDirectory(at: filesDir, withIntermediateDirectories: true)
        let attachment = filesDir.appendingPathComponent("fresh.txt")
        try Data("ok".utf8).write(to: attachment)
        store.saveDraftInBackground(newer, key: key)
        store.flushDrafts()

        XCTAssertTrue(FileManager.default.fileExists(atPath: attachment.path), "superseded removal must not delete newer attachments")
        let reloaded = LocalStore(root: root)
        XCTAssertEqual(reloaded.draft(key: key)?.answers.first?.text, "newer")

        store.saveDraftInBackground(older, key: key)
        store.removeDraft(key: key)
        let reloadedAfterDelete = LocalStore(root: root)
        XCTAssertNil(reloadedAfterDelete.draft(key: key), "synchronous removal must win over earlier queued save")
    }

    func testVaultDoesNotPinFallbackPhoneIdOnTransientKeychainFailure() {
        final class FlakySecretStore: SecretStore, @unchecked Sendable {
            private let lock = NSLock()
            var failReads = true
            var stored: Data
            init(stored: Data) { self.stored = stored }
            func get(_ account: String) -> Data? {
                if case .found(let data) = getResult(account) { return data }
                return nil
            }
            func getResult(_ account: String) -> SecretReadResult {
                lock.lock(); defer { lock.unlock() }
                if failReads { return .failed(errSecInteractionNotAllowed) }
                return .found(stored)
            }
            func set(_ data: Data, for account: String) throws {
                lock.lock(); defer { lock.unlock() }
                stored = data
            }
            func delete(_ account: String) {}
            func accounts(prefix: String) -> [String] { [] }
        }
        let realId = Bytes.newId()
        let secrets = FlakySecretStore(stored: Data(realId.utf8))
        let vault = Vault(secrets: secrets)
        let fallback = vault.phoneId()
        XCTAssertNotEqual(fallback, realId)
        secrets.failReads = false
        XCTAssertEqual(vault.phoneId(), realId, "once Keychain recovers, Vault must read and cache the real stored phone ID")
        XCTAssertEqual(vault.phoneId(), realId)
    }

    func testOutboxKeepsOrder() {
        let body = JSONValue.object(["a": .int(1)])
        store.saveOutbox(OutboxItem(clientMsgId: "b", macId: "m", kind: .answer, subject: "r", type: "answer.submit", body: body, createdAt: Date(timeIntervalSince1970: 20)))
        store.saveOutbox(OutboxItem(clientMsgId: "a", macId: "m", kind: .confirm, subject: "r2", type: "confirm.decide", body: body, createdAt: Date(timeIntervalSince1970: 10)))
        XCTAssertEqual(store.outboxItems().map(\.clientMsgId), ["a", "b"])
        store.removeOutbox("a")
        XCTAssertEqual(store.outboxItems().map(\.clientMsgId), ["b"])
    }

    func testHistoryIsBoundedByCountAndAge() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        func entry(_ id: String, age: TimeInterval) -> HistoryEntry {
            HistoryEntry(
                id: id, macId: "m", macName: "Mac", request: view(id), outcome: .answered,
                receivedAt: now.addingTimeInterval(-age - 5), finishedAt: now.addingTimeInterval(-age)
            )
        }
        store.appendHistory(entry("old", age: LocalStore.historyMaxAge + 3600), now: now)
        XCTAssertTrue(store.history().isEmpty, "entries older than 90 days are pruned")

        for index in 0..<(LocalStore.historyLimit + 20) {
            store.appendHistory(entry("e\(index)", age: Double(index)), now: now)
        }
        let kept = store.history()
        XCTAssertEqual(kept.count, LocalStore.historyLimit)
        XCTAssertEqual(kept.first?.id, "e0", "newest first")
        XCTAssertFalse(kept.contains { $0.id == "e\(LocalStore.historyLimit + 5)" })

        store.appendHistory(entry("e0", age: 0), now: now)
        XCTAssertEqual(store.history().filter { $0.id == "e0" }.count, 1, "re-adding replaces")
    }

    func testHistoryKeepsTheNotesThatWentWithTheAnswer() throws {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let notes = [AnnotationItem(quote: "passage", note: "why?"), AnnotationItem(quote: "other", note: "and this?")]
        let entry = HistoryEntry(
            id: "h", macId: "m", macName: "Mac", request: view("r"), outcome: .answered,
            answers: [AnswerItem(q: 0, sel: [0])], annotations: notes, receivedAt: now, finishedAt: now
        )
        store.appendHistory(entry, now: now)
        XCTAssertEqual(store.history(), [entry])
        XCTAssertEqual(store.history().first?.annotations, notes)

        // An entry written before notes existed has no such key, and still opens.
        guard var stored = try JSONSerialization.jsonObject(with: JSONEncoder().encode(entry)) as? [String: Any] else {
            return XCTFail("an object")
        }
        stored["annotations"] = nil
        let old = try JSONDecoder().decode(HistoryEntry.self, from: JSONSerialization.data(withJSONObject: stored))
        XCTAssertTrue(old.annotations.isEmpty)
        XCTAssertEqual(old.answers, entry.answers)
    }

    func testForgetRemovesEverythingOfOneMac() {
        let now = Date()
        for mac in ["m1", "m2"] {
            store.appendHistory(HistoryEntry(id: "\(mac)-h", macId: mac, macName: mac, request: view("r"), outcome: .answered, receivedAt: now, finishedAt: now))
            store.saveMeta(MacMeta(lastEpoch: "e"), macId: mac)
            store.saveOutbox(OutboxItem(clientMsgId: "\(mac)-o", macId: mac, kind: .answer, subject: nil, type: "answer.submit", body: .null, createdAt: now))
        }
        store.forget(macId: "m1")
        XCTAssertEqual(store.history().map(\.macId), ["m2"])
        XCTAssertEqual(store.outboxItems().map(\.macId), ["m2"])
        XCTAssertNil(store.meta(macId: "m1").lastEpoch)
        XCTAssertEqual(store.meta(macId: "m2").lastEpoch, "e")
    }

    // MARK: title timelines (docs/specs/session-title-sync.md §7.5)

    private func titles(_ prefix: String) -> [SessionTitleChange] {
        [SessionTitleChange(t: 1, title: prefix + " one", src: "agent"), SessionTitleChange(t: 2, title: prefix + " two", src: "manual")]
    }

    func testTitleTimelinesAreKeptPerMacAndSessionAndSurviveARestart() {
        XCTAssertTrue(store.titleTimelines().isEmpty)
        XCTAssertTrue(store.saveTitleTimeline(titles("a"), macId: "m1", agentKey: "claude:s1"))
        XCTAssertTrue(store.saveTitleTimeline(titles("b"), macId: "m2", agentKey: "claude:s1"), "another Mac, the same session id")
        let key1 = LocalStore.titleTimelineKey(macId: "m1", agentKey: "claude:s1")
        XCTAssertEqual(store.titleTimelines()[key1], titles("a"))
        XCTAssertEqual(store.titleTimelines().count, 2)

        let reopened = LocalStore(root: root)
        XCTAssertEqual(reopened.titleTimelines()[key1], titles("a"), "on disk")
    }

    func testTheSameListAgainIsNotAChange() {
        XCTAssertTrue(store.saveTitleTimeline(titles("a"), macId: "m1", agentKey: "claude:s1"))
        XCTAssertFalse(store.saveTitleTimeline(titles("a"), macId: "m1", agentKey: "claude:s1"))
        XCTAssertTrue(store.saveTitleTimeline(titles("b"), macId: "m1", agentKey: "claude:s1"), "a different list replaces")
        XCTAssertEqual(store.titleTimelines().count, 1)
        XCTAssertEqual(store.titleTimelines().values.first, titles("b"))
    }

    func testTitleTimelinesAreBoundedByCountAndAge() {
        let now = Date()
        let longAgo = now.addingTimeInterval(-LocalStore.historyMaxAge - 3600)
        store.saveTitleTimeline(titles("old"), macId: "m", agentKey: "claude:old", now: longAgo)
        XCTAssertEqual(store.titleTimelines().count, 1)
        store.saveTitleTimeline(titles("new"), macId: "m", agentKey: "claude:new", now: now)
        XCTAssertEqual(
            Array(store.titleTimelines().keys), [LocalStore.titleTimelineKey(macId: "m", agentKey: "claude:new")],
            "a list kept longer than the history's age is dropped when the next one is saved"
        )

        for index in 0..<(LocalStore.titleTimelineLimit + 20) {
            store.saveTitleTimeline(titles("t\(index)"), macId: "m", agentKey: "claude:s\(index)", now: now.addingTimeInterval(Double(index)))
        }
        let kept = store.titleTimelines()
        XCTAssertEqual(kept.count, LocalStore.titleTimelineLimit)
        XCTAssertNil(kept[LocalStore.titleTimelineKey(macId: "m", agentKey: "claude:s0")], "the oldest told go first")
        XCTAssertNotNil(kept[LocalStore.titleTimelineKey(macId: "m", agentKey: "claude:s\(LocalStore.titleTimelineLimit + 19)")])
    }

    func testClearingTheHistoryAndForgettingAMacTakeTheirTitleTimelines() {
        store.saveTitleTimeline(titles("a"), macId: "m1", agentKey: "claude:s1")
        store.saveTitleTimeline(titles("b"), macId: "m2", agentKey: "claude:s1")
        store.forget(macId: "m1")
        XCTAssertEqual(Array(store.titleTimelines().keys), [LocalStore.titleTimelineKey(macId: "m2", agentKey: "claude:s1")])
        store.clearHistory()
        XCTAssertTrue(store.titleTimelines().isEmpty)
        XCTAssertTrue(LocalStore(root: root).titleTimelines().isEmpty, "gone from disk as well")
    }

    func testTrafficIsPerMonth() {
        XCTAssertEqual(store.traffic(month: "2026-10").sentBytes, 0)
        store.saveTraffic(TrafficStats(month: "2026-10", sentBytes: 5, receivedBytes: 7, sentMessages: 1, receivedMessages: 2))
        XCTAssertEqual(store.traffic(month: "2026-10").receivedBytes, 7)
        XCTAssertEqual(store.traffic(month: "2026-11").receivedBytes, 0, "a new month starts at zero")
    }

    func testTheBrokerEstimateIsCountedFromRecordedBytes() {
        func stats(_ bytes: UInt64) -> TrafficStats {
            TrafficStats(month: "2026-10", sentBytes: bytes / 2, receivedBytes: bytes - bytes / 2)
        }
        XCTAssertEqual(stats(1000).brokerEstimateBytes, 1000, "each endpoint contributes its own leg")
        XCTAssertEqual(stats(1001).brokerEstimateBytes, 1001, "an odd total loses no byte to the split")
    }

    func testVaultPhoneIdIsCachedInMemory() {
        final class CountingSecretStore: SecretStore, @unchecked Sendable {
            private let backing = MemorySecretStore()
            private let lock = NSLock()
            var getCalls = 0
            func get(_ account: String) -> Data? {
                lock.lock(); getCalls += 1; lock.unlock()
                return backing.get(account)
            }
            func set(_ data: Data, for account: String) throws { try backing.set(data, for: account) }
            func delete(_ account: String) { backing.delete(account) }
            func accounts(prefix: String) -> [String] { backing.accounts(prefix: prefix) }
        }
        let secrets = CountingSecretStore()
        let vault = Vault(secrets: secrets)
        let first = vault.phoneId()
        for _ in 0..<10 {
            XCTAssertEqual(vault.phoneId(), first)
        }
        XCTAssertEqual(secrets.getCalls, 1, "subsequent phoneId reads must hit memory cache, not Keychain")
    }

    func testLocalStoreHasDraftTracksBackgroundSavesImmediately() {
        let key = "mac/req-draft"
        XCTAssertFalse(store.hasDraft(key: key))
        let draft = Draft(answers: [DraftAnswer(selected: [], text: "in progress", attachments: [])])
        store.saveDraftInBackground(draft, key: key)
        XCTAssertTrue(store.hasDraft(key: key))
        XCTAssertEqual(store.draft(key: key), draft)
        store.removeDraftInBackground(key: key)
        XCTAssertFalse(store.hasDraft(key: key))
        XCTAssertNil(store.draft(key: key))
    }
}
