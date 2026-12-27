package com.naituw.humaninloop.store

import com.naituw.humaninloop.protocol.AgentRef
import com.naituw.humaninloop.protocol.AnswerItem
import com.naituw.humaninloop.protocol.AnswerSubmit
import com.naituw.humaninloop.protocol.AskView
import com.naituw.humaninloop.protocol.AttachmentAnnotationGroup
import com.naituw.humaninloop.protocol.AttachmentAnnotationTarget
import com.naituw.humaninloop.protocol.Caps
import com.naituw.humaninloop.protocol.ConfirmDecide
import com.naituw.humaninloop.protocol.HtmlAnnotationEntry
import com.naituw.humaninloop.protocol.ImageMark
import com.naituw.humaninloop.protocol.ImageMarkGeometry
import com.naituw.humaninloop.protocol.KEY_BYTES
import com.naituw.humaninloop.protocol.KID_PAIR
import com.naituw.humaninloop.protocol.MarkEntry
import com.naituw.humaninloop.protocol.MessageView
import com.naituw.humaninloop.protocol.NoteAckBatch
import com.naituw.humaninloop.protocol.ProjectRef
import com.naituw.humaninloop.protocol.PushPlain
import com.naituw.humaninloop.protocol.PushProbeAck
import com.naituw.humaninloop.protocol.RequestSummary
import com.naituw.humaninloop.protocol.RequestView
import com.naituw.humaninloop.protocol.SessionEdit
import com.naituw.humaninloop.protocol.SessionEditOp
import com.naituw.humaninloop.protocol.SessionTitleChange
import com.naituw.humaninloop.protocol.TaskCreate
import com.naituw.humaninloop.protocol.TextAttachmentEntry
import com.naituw.humaninloop.protocol.TrafficRecord
import com.naituw.humaninloop.protocol.WireMessage
import com.naituw.humaninloop.protocol.isValidId
import com.naituw.humaninloop.protocol.randomDeviceId
import com.naituw.humaninloop.protocol.randomEventId
import com.naituw.humaninloop.protocol.sealPush
import com.naituw.humaninloop.protocol.sha256Hex
import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import java.io.File
import java.io.IOException

class LocalStoreAndTombstoneTest {
    @TempDir lateinit var directory: File

    private val day = 86_400_000L
    private var now = 1_792_900_000_000L
    private val mac = randomDeviceId()
    private val other = randomDeviceId()
    private val pairing = PairedMacSecret(
        mac, "Desktop", "imac", KID_PAIR, ByteArray(KEY_BYTES) { 1 }, ByteArray(KEY_BYTES) { 2 }, now, "mac",
    )
    private val request = RequestView(
        "req1", "ask", now, AgentRef("agent", "Helper"), ProjectRef("p", "SampleApp"), "local", "hash",
        sessionTitle = "Deployment review", agentKey = "agent:session",
        ask = AskView(true, MessageView("Choose the release channel", emptyList()), emptyList(), false, true),
    )
    private val summary = RequestSummary(
        request.id, request.kind, request.project, request.agent, now, "Choose", "hash", 123u,
    )
    private val entry = HistoryEntry(mac, "Desktop", request, HistoryOutcome.ANSWERED, now)

    private fun disk() = AtomicJsonLocalStore(directory) { now }

    @Test
    fun atomicRoundTripKeepsDraftFilesAnnotationsMetadataAndPreferencesIsolated() {
        val store = disk()
        val item = CachedRequest(mac, summary, request, now)
        store.saveRequest(item)
        store.saveRequest(item.copy(macId = other))
        store.saveRequest(item.copy(acked = true))
        val file = DraftAttachment("file", "note.txt", "text/plain", 3, false, "../local")
        val draft = Draft(
            answers = listOf(DraftAnswer(listOf(1), "Proceed", listOf(file))),
            todoIds = listOf("todo-1"),
            annotations = listOf(DraftAnnotation(1, 0, 6, "Choose", "This part")),
            attachmentAnnotations = listOf(
                AttachmentAnnotationGroup.Text(
                    AttachmentAnnotationTarget.Attachment(index = 0),
                    listOf(TextAttachmentEntry("here", "Review", start = 1, end = 5)),
                ),
                AttachmentAnnotationGroup.Image(
                    AttachmentAnnotationTarget.ReplyImage(0, imageId = "img"),
                    listOf(ImageMark(1, ImageMarkGeometry.Pin(0.2, 0.7), "Here")),
                ),
                AttachmentAnnotationGroup.Html(
                    AttachmentAnnotationTarget.InlineHtml(0),
                    listOf(HtmlAnnotationEntry.Text(1, "a", "title", "#title", note = "Update")),
                ),
            ),
            updatedAtMs = now,
        )
        val bytes = byteArrayOf(1, 2, 3)
        store.saveDraftAttachment(mac, request.id, file.localName, bytes)
        store.saveDraft(mac, request.id, draft)
        val meta = MacMeta(
            "Desktop", "imac", "Office", "mac-mini", now, Caps(true, false, true, bgMqttPush = true),
            listOf(MarkEntry("agent:session", "star", "blue", 123u)), 5u, now,
        )
        store.saveMeta(mac, meta)
        assertEquals(60, store.preferences.bgKeepAliveSecs)
        val prefs = UserPreferences(DeliveryMode.HYBRID, 120, false, "Phone", "android-phone", true, true, true)
        store.preferences = prefs

        val opened = disk()
        assertEquals(2, opened.cachedRequests().size)
        assertEquals(item.copy(acked = true), opened.cachedRequests(mac).single())
        assertEquals(draft, opened.draft(mac, request.id))
        assertArrayEquals(bytes, opened.draftAttachment(mac, request.id, file.localName))
        assertNull(opened.draftAttachment(other, request.id, file.localName))
        assertEquals(meta, opened.meta(mac))
        assertEquals(prefs, opened.preferences)
        assertFalse(directory.walk().any { it.extension == "tmp" })
        opened.removeRequest(mac, request.id)
        assertEquals(draft, opened.draft(mac, request.id))
        opened.saveDraft(mac, request.id, Draft())
        assertNull(disk().draft(mac, request.id))
        assertNull(disk().draftAttachment(mac, request.id, file.localName))
        assertEquals(other, disk().cachedRequests().single().macId)
    }

    @Test
    fun outboxReplaysAllLogicalSubmissionsWithOriginalIdsAndBodiesInOrder() {
        val messages = listOf<WireMessage>(
            AnswerSubmit("m1", "req1", "submit", listOf(AnswerItem(0, text = "Yes"))),
            ConfirmDecide("m2", "req2", wireIndex = 1),
            TaskCreate("m3", "workspace", "agent", "ask", "Review"),
            SessionEdit("m4", "agent:session", SessionEditOp.SET_TITLE, title = "New"),
            NoteAckBatch("m5", listOf("n1", "n2")),
        )
        val items = messages.mapIndexed { index, message -> OutboxItem(mac, message, now + index) }
        val store = disk()
        items.reversed().forEach(store::saveOutbox)
        store.saveOutbox(items.first().copy(attempts = 2, failure = "offline"))
        store.saveOutbox(OutboxItem(other, NoteAckBatch("m6", listOf("n3")), now))
        val opened = disk()
        assertEquals(messages, opened.outboxItems(mac).map { it.message() })
        assertEquals(items.first().copy(attempts = 2, failure = "offline"), opened.outboxItems(mac).first())
        opened.removeOutbox("m1")
        assertEquals(items.drop(1), disk().outboxItems(mac))
        opened.forget(mac)
        assertEquals("m6", disk().outboxItems().single().clientMsgId)
    }

    @Test
    fun historyRetainsLatestFiveHundredAndIncludesExactlyNinetyDays() {
        val store = disk()
        val boundary = entry.copy(id = "boundary", finishedAtMs = now - 90 * day)
        store.appendHistory(listOf(boundary, boundary.copy(id = "expired", finishedAtMs = boundary.finishedAtMs - 1)))
        assertEquals(listOf(boundary), disk().history())
        now++
        assertTrue(disk().history().isEmpty())
        store.appendHistory((0..500).map { entry.copy(id = "id-$it", finishedAtMs = now - it) }.reversed())
        val opened = disk()
        assertEquals((0..499).map { "id-$it" }, opened.history().map { it.id })
        val updated = entry.copy(id = "id-300", finishedAtMs = now + 1, outcome = HistoryOutcome.DISMISSED)
        opened.appendHistory(updated)
        val rows = disk().history()
        assertEquals(500, rows.size)
        assertEquals(updated, rows.first())
    }

    @Test
    fun historySearchScopesFormerTitlesToTheRightMacAndClearsThemWithHistory() {
        val store = disk()
        store.appendHistory(listOf(entry, entry.copy(macId = other, id = "other")))
        val changes = listOf(SessionTitleChange(1, "Old release plan", "manual"), SessionTitleChange(2, "Launch", "auto"))
        val agentKey = requireNotNull(request.agentKey)
        assertTrue(store.saveTitleTimeline(mac, agentKey, changes))
        assertFalse(store.saveTitleTimeline(mac, agentKey, changes))
        val opened = disk()
        assertEquals(2, opened.searchHistory("release channel").size)
        assertEquals(2, opened.searchHistory("DEPLOYMENT").size)
        assertEquals(listOf(entry), opened.searchHistory("old RELEASE plan"))
        assertEquals(listOf(entry), opened.searchHistory("Launch"))
        opened.clearHistory()
        assertTrue(disk().history().isEmpty())
        assertTrue(disk().titleTimelines().isEmpty())
    }

    @Test
    fun titleCacheKeepsThreeHundredSessionsAndFiftyChangesUntilNinetyDays() {
        val store = InMemoryLocalStore { now }
        val changes = (0..50).map { SessionTitleChange(it.toLong(), "Title $it", "manual") }
        for (i in 0..300) {
            store.saveTitleTimeline(mac, "session:$i", changes.take(1))
            now++
        }
        store.saveTitleTimeline(mac, "session:300", changes)
        val kept = store.titleTimelines()
        assertEquals(300, kept.size)
        assertEquals("session:1", kept.last().agentKey)
        assertEquals(changes.takeLast(50), kept.first().changes)
        now += 90 * day
        assertEquals("session:300", store.titleTimelines().single().agentKey)
        now++
        assertTrue(store.titleTimelines().isEmpty())
    }

    @Test
    fun ledgerMergesCumulativeCountersAndSurvivesForgetWithReminderSettings() {
        val broker = "broker.example.invalid"
        val month = "2026-11"
        val record = TrafficRecord(broker, month, mac, 10u, 20u, 3u, 4u, now, macName = "Desktop")
        val older = record.copy(bytesIn = 20u, msgsIn = 1u, macName = "Old", updatedAt = now - 1, deviceKind = "mac")
        val phone = record.copy(deviceKind = "phone", macId = other, bytesOut = 1uL shl 30)
        val ledger = TrafficLedger().merge(
            listOf(record, older, phone, record.copy(month = "2026-10"), record.copy(broker = "elsewhere")),
            broker, month,
        )
        assertEquals(listOf(record.copy(bytesIn = 20u), phone), ledger.records(broker, month))
        assertEquals(ledger, ledger.merge(listOf(older), broker, month))
        val store = disk()
        store.saveTrafficLedger(ledger)
        store.preferences = store.preferences.copy(trafficReminderStep = TrafficReminderStep.GB5)
        store.saveMeta(mac, MacMeta(macName = "Desktop"))
        store.appendHistory(entry)
        store.saveTitleTimeline(mac, "agent:session", listOf(SessionTitleChange(1, "Title", "manual")))
        store.saveDraft(mac, request.id, Draft(answers = listOf(DraftAnswer(text = "reply"))))
        store.saveDraftAttachment(mac, request.id, "file", byteArrayOf(1))
        store.setDisplayed(mac, request.id, true)
        store.forget(mac)
        val opened = disk()
        assertEquals(MacMeta(), opened.meta(mac))
        assertTrue(opened.history().isEmpty())
        assertTrue(opened.titleTimelines().isEmpty())
        assertNull(opened.draft(mac, request.id))
        assertNull(opened.draftAttachment(mac, request.id, "file"))
        assertTrue(opened.displayedRequestIds(mac).isEmpty())
        assertEquals(ledger, opened.trafficLedger())
        assertEquals(TrafficReminderStep.GB5, opened.preferences.trafficReminderStep)
        val bytes = opened.trafficLedger().recordedBytes(broker, month)
        assertEquals((1uL shl 30) + 50u, bytes)
        assertEquals(TrafficReminder(1, true), TrafficReminder.due(bytes, TrafficReminderStep.GB1))
        assertNull(TrafficReminder.due(bytes, TrafficReminderStep.OFF))
        val gb = 1uL shl 30
        assertNull(TrafficReminder.due(gb - gb / 5u - 1u, TrafficReminderStep.GB1))
        assertEquals(TrafficReminder(1, false), TrafficReminder.due(gb - gb / 5u, TrafficReminderStep.GB1))
    }

    @Test
    fun resolvedAndSeenEventsExpireAtTwentyFourHoursAcrossRestarts() {
        val vault = InMemoryVault().apply { savePairing(pairing) }
        val rid = request.id
        val alert = PushPlain("ask", "Desktop", "Helper", "SampleApp", "Question", now, randomEventId(), rid)
        val resolved = alert.copy(k = "resolved", eid = randomEventId())
        fun receive(plain: PushPlain) = PushDecryptor(vault, disk()) { now }.decrypt(
            sealPush(pairing.m2p, mac, KID_PAIR, plain),
        )
        disk().setDisplayed(mac, rid, true)
        disk().setDisplayed(other, rid, true)
        assertEquals(DecryptedPush(mac, resolved), receive(resolved))
        assertTrue(disk().isResolved(mac, rid))
        assertFalse(disk().isResolved(other, rid))
        assertTrue(disk().displayedRequestIds(mac).isEmpty())
        assertEquals(listOf(rid), disk().displayedRequestIds(other))
        assertEquals(PushDecryptor.Failure.ALREADY_RESOLVED, receive(alert))
        now += day - 1
        assertTrue(disk().isResolved(mac, rid))
        assertEquals(PushDecryptor.Failure.DUPLICATE, receive(alert.copy(ts = now)))
        assertEquals(PushDecryptor.Failure.ALREADY_RESOLVED, receive(alert.copy(ts = now, eid = randomEventId())))
        now++
        assertFalse(disk().isResolved(mac, rid))
        val fresh = alert.copy(ts = now)
        assertEquals(DecryptedPush(mac, fresh), receive(fresh))
    }

    @Test
    fun displayedIdsTrackActualPresentationAndReportHelloOverflowPerMac() {
        val store = InMemoryLocalStore { now }
        for (i in 0..64) store.setDisplayed(mac, "req-$i", true)
        store.setDisplayed(mac, "req-1", true)
        store.setDisplayed(other, "separate", true)
        assertEquals(65, store.displayedRequestIds(mac).size)
        val hello = store.displayedForHello(mac)
        assertEquals(64, hello.displayedRequestIds.size)
        assertTrue(hello.displayedOverflow)
        store.setDisplayed(mac, "req-1", false)
        assertFalse(store.displayedForHello(mac).displayedOverflow)
        store.markResolved(mac, "req-2")
        store.setDisplayed(mac, "req-2", true)
        assertFalse("req-2" in store.displayedRequestIds(mac))
        assertEquals(listOf("separate"), store.displayedRequestIds(other))
    }

    @Test
    fun vaultPersistsIdentityRelayScopedHandlesAndDisconnectedProbeReceipts() {
        val file = File(directory, "vault.json")
        val vault = FileVault(file)
        val id = vault.phoneId
        assertTrue(isValidId(id))
        assertEquals(id, FileVault(file).phoneId)
        val relay = "https://relay.example.invalid/Push"
        val second = "https://relay.example.invalid/push"
        val broker = BrokerConfig("broker.example.invalid", 8883, 443, "user", "test", relay, lastVia = "tls")
        vault.saveBroker(broker)
        vault.savePairing(pairing)
        val registration = CachedPushRegistration(
            " HTTPS://Relay.Example.Invalid:443/Push/ ", "fcm", "digest", "fid", "prod", "v2.first",
            now / 1000 + 3600, mapOf(mac to 7L, other to 3L),
        )
        vault.savePushRegistration(registration)
        vault.savePushRegistration(registration.copy(relayUrl = second, handle = "v2.second"))
        val receipt = PendingProbeAck(mac, "probe-1", 7, now, wasBackgroundLocked = true)
        vault.savePendingProbeAck(receipt)
        vault.savePendingProbeAck(receipt)
        assertThrows(IllegalArgumentException::class.java) {
            vault.savePendingProbeAck(receipt.copy(probeNonce = "foreground", wasBackgroundLocked = false))
        }
        val opened = FileVault(file)
        assertEquals(broker, opened.broker)
        assertEquals(pairing, opened.pairing(mac))
        assertEquals(setOf(relay, second), opened.pushRegistrations.keys)
        assertEquals(registration.copy(relayUrl = relay), opened.pushRegistration("$relay/"))
        assertEquals("v2.second", opened.pushRegistration(second)?.handle)
        assertNull(opened.pushRegistration(""))
        assertNull(opened.pushRegistration("https://other.example.invalid/Push"))
        assertEquals(receipt, opened.pendingProbeAcks.single())
        assertEquals(PushProbeAck("probe-1", 7u), receipt.toWire())
        opened.removePendingProbeAck(mac, receipt.probeNonce)
        assertTrue(FileVault(file).pendingProbeAcks.isEmpty())
        opened.savePendingProbeAck(receipt)
        opened.removePairing(mac)
        assertTrue(FileVault(file).pendingProbeAcks.isEmpty())
        assertEquals(mapOf(other to 3L), opened.pushRegistration(relay)?.verifiedByMac)
        assertNull(opened.pairing(mac))
        opened.forgetAll()
        val cleared = FileVault(file)
        assertEquals(id, cleared.phoneId)
        assertTrue(cleared.pushRegistrations.isEmpty())
        assertNull(cleared.broker)
    }

    @Test
    fun vaultOwnsItsKeyBytesAcrossReadsAndSubsequentWrites() {
        val file = File(directory, "vault.json")
        val vault = FileVault(file)
        val input = pairing.copy(m2p = pairing.m2p.copyOf())
        vault.savePairing(input)
        input.m2p.fill(0)
        requireNotNull(vault.pairing(mac)).p2m.fill(0)
        vault.pairings.getValue(mac).m2p.fill(0)
        assertEquals(pairing, vault.pairing(mac))
        vault.saveBroker(BrokerConfig("broker.example.invalid", 8883, 443, "user", "test", ""))
        assertEquals(pairing, FileVault(file).pairing(mac))
    }

    @Test
    fun failedVaultWriteDoesNotPublishAnUncommittedChange() {
        val file = File(directory, "vault.json")
        FileVault(file).savePairing(pairing)
        val failedWriter = object : VaultCipher {
            override fun decrypt(blob: ByteArray) = blob
            override fun encrypt(plaintext: ByteArray): ByteArray = throw IOException("Unavailable key")
        }
        val vault = FileVault(file, failedWriter)
        assertThrows(IOException::class.java) { vault.removePairing(mac) }
        assertEquals(pairing, vault.pairing(mac))
        assertEquals(pairing, FileVault(file).pairing(mac))
    }

    @Test
    fun unreadableVaultIsNeverReplacedWithANewIdentity() {
        val file = File(directory, "vault.json")
        file.writeText("{")
        assertThrows(IllegalArgumentException::class.java) { FileVault(file) }
        assertEquals("{", file.readText())
    }

    @Test
    fun downloadedAssetsRequireIntegrityAndEvictLeastRecentlyUsedAcrossReopens() {
        fun cache() = AtomicJsonLocalStore(directory, assetCacheBytes = 6)
        val full = AssetKey(mac, "asset")
        val preview = full.copy(variant = "preview")
        val remote = full.copy(macId = other)
        val bytes = byteArrayOf(1, 2, 3)
        val digest = sha256Hex(bytes)
        val store = cache()
        assertFalse(store.saveAsset(full, bytes, "wrong"))
        assertTrue(store.saveAsset(full, bytes, digest))
        assertTrue(store.saveAsset(preview, byteArrayOf(4, 5, 6)))
        assertNull(store.asset(full, "wrong"))
        assertArrayEquals(bytes, cache().asset(full, digest))
        assertTrue(cache().saveAsset(remote, bytes))
        assertNull(cache().asset(preview))
        assertArrayEquals(bytes, cache().asset(full))
        cache().forget(other)
        assertNull(cache().asset(remote))
        val file = File(directory, "assets").walkTopDown().single { it.isFile }
        file.writeBytes(byteArrayOf(7, 8, 9))
        assertNull(cache().asset(full))
        assertFalse(file.exists())
    }
}
