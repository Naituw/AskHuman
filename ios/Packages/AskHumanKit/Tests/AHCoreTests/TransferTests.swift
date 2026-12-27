import XCTest
import CryptoKit
@testable import AHProtocol
@testable import AHStore
@testable import AHTransport
@testable import AHCore

final class TransferTests: XCTestCase {
    private func asset(_ id: String = Bytes.newId(), size: Int, tooLarge: Bool = false) -> AssetRef {
        AssetRef(assetId: id, name: "file.bin", size: UInt64(size), mime: "application/octet-stream", isImage: false, tooLarge: tooLarge)
    }

    private func randomData(_ count: Int) -> Data { Data((0..<count).map { _ in UInt8.random(in: 0...255) }) }

    /// A request in the inbox, which uploads need.
    private func pairedWithRequest(_ h: Harness) async -> RequestView {
        await h.pair()
        let request = sampleAsk()
        await h.mac.deliver(request)
        await eventually("inbox") { await h.state().inbox.count == 1 }
        return request
    }

    // MARK: downloads

    func testAnExportContinuesInTheBackgroundWithoutClaimingForegroundPresence() async throws {
        let h = Harness()
        await h.pair()
        let data = randomData(100)
        let ref = asset(size: data.count)
        h.mac.register(asset: ref.assetId, data: data)
        h.mac.dropAssetGets = 1
        let task = Task { try await h.engine.downloadForExport(macId: h.mac.macId, asset: ref) { _ in } }
        await eventually("export starts") { h.mac.count(AssetGet.type) == 1 }
        await h.engine.setForeground(false)
        XCTAssertTrue(h.phone.isConnected)
        XCTAssertEqual(h.presence(of: h.phoneId)?.o, 1)
        XCTAssertEqual(h.presence(of: h.phoneId)?.fg, 0)
        await h.advance(until: { h.mac.count(AssetGet.type) == 2 }, "export retries in the background")
        let url = try await task.value
        XCTAssertEqual(try Data(contentsOf: url), data)
        XCTAssertFalse(h.phone.isConnected, "the last export releases the background connection")
    }

    func testAReceiverCanRequestItsFileAfterTheAppAlreadyDisconnected() async throws {
        let h = Harness()
        await h.pair()
        let data = randomData(100)
        let ref = asset(size: data.count)
        h.mac.register(asset: ref.assetId, data: data)
        await h.engine.setForeground(false)
        let progress = Counter()
        let task = Task { try await h.engine.downloadForExport(macId: h.mac.macId, asset: ref) { progress.record($0) } }
        await h.advance(until: { progress.last == 1 }, step: 0.2, limit: 15, "the receiver's lazy download")
        let url = try await task.value
        XCTAssertEqual(try Data(contentsOf: url), data)
        XCTAssertFalse(h.phone.isConnected)
        XCTAssertEqual(h.presence(of: h.phoneId)?.fg, 0)
    }

    func testAReceiverArrivingDuringGoodbyeWaitsForTheFreshConnection() async throws {
        let h = Harness()
        await h.pair()
        let data = randomData(100)
        let ref = asset(size: data.count)
        h.mac.register(asset: ref.assetId, data: data)
        let gate = ExportGate()
        let topic = Wire.topicPresence(user: "u1", deviceId: h.phoneId)
        h.phone.beforePublish = { name in if name == topic { await gate.hold() } }
        let leaving = Task { await h.engine.setForeground(false) }
        await eventually("the goodbye is in flight") { await gate.isHolding }
        let progress = Counter()
        let export = Task { try await h.engine.downloadForExport(macId: h.mac.macId, asset: ref) { progress.record($0) } }
        await Task.yield()
        XCTAssertEqual(h.mac.count(AssetGet.type), 0)
        h.phone.beforePublish = nil
        await gate.release()
        await leaving.value
        await h.advance(until: { progress.last == 1 }, step: 0.2, limit: 15, "the export reconnects after goodbye")
        let url = try await export.value
        XCTAssertEqual(try Data(contentsOf: url), data)
        XCTAssertFalse(h.phone.isConnected)
    }

    func testAFileAlreadyCachedExportsOfflineWithoutOpeningAConnection() async throws {
        let h = Harness()
        await h.pair()
        let data = randomData(100)
        let ref = asset(size: data.count)
        h.mac.register(asset: ref.assetId, data: data)
        _ = try await h.engine.download(macId: h.mac.macId, asset: ref) { _ in }
        await h.engine.setForeground(false)
        let url = try await h.engine.downloadForExport(macId: h.mac.macId, asset: ref) { _ in }
        XCTAssertEqual(try Data(contentsOf: url), data)
        XCTAssertFalse(h.phone.isConnected)
        XCTAssertEqual(h.mac.count(AssetGet.type), 1)
    }

    func testCancellingOneExportKeepsTheOtherExportConnected() async throws {
        let h = Harness()
        await h.pair()
        let first = asset(size: 100), second = asset(size: 100)
        h.mac.register(asset: first.assetId, data: randomData(100))
        h.mac.register(asset: second.assetId, data: randomData(100))
        h.mac.dropAssetGets = 100
        let a = Task { try await h.engine.downloadForExport(macId: h.mac.macId, asset: first) { _ in } }
        let b = Task { try await h.engine.downloadForExport(macId: h.mac.macId, asset: second) { _ in } }
        await eventually("both exports") { h.mac.count(AssetGet.type) == 2 }
        await h.engine.setForeground(false)
        a.cancel()
        _ = await a.result
        XCTAssertTrue(h.phone.isConnected)
        b.cancel()
        _ = await b.result
        XCTAssertFalse(h.phone.isConnected)
    }

    func testChangedHtmlResumesWithTheVerifiedOriginalRequest() async throws {
        let h = Harness()
        h.mac.caps.htmlBlocks = true
        await h.pair()
        let data = Data(repeating: 17, count: Wire.assetChunkBytes + 1)
        let ref = AssetRef(assetId: Bytes.newId(), name: "mockup.html", size: UInt64(data.count), mime: "text/html", isImage: false)
        h.mac.register(asset: ref.assetId, data: data)
        let task = Task { try await h.engine.download(macId: h.mac.macId, asset: ref) { _ in } }
        await eventually("HTML manifest request") { h.mac.count(HtmlGet.type) == 1 }
        await h.mac.sendDown(AssetError(assetId: ref.assetId, reason: "changed"), to: h.vault.phoneId())
        let url = try await task.value
        XCTAssertEqual(try Data(contentsOf: url), data)
        XCTAssertEqual(h.mac.count(AssetGet.type), 1)
    }

    func testAnOlderMacGetsTheOriginalRequestForLargeHtml() async throws {
        let h = Harness()
        await h.pair()
        let data = Data(repeating: 33, count: Wire.assetChunkBytes + 1)
        let ref = AssetRef(assetId: Bytes.newId(), name: "mockup.html", size: UInt64(data.count), mime: "text/html", isImage: false)
        h.mac.register(asset: ref.assetId, data: data)
        let url = try await h.engine.download(macId: h.mac.macId, asset: ref) { _ in }
        XCTAssertEqual(try Data(contentsOf: url), data)
        XCTAssertEqual(h.mac.count(AssetGet.type), 1)
        XCTAssertEqual(h.mac.count(HtmlGet.type), 0)
    }

    func testDirectHandshakeTimeoutFallsBackAndANewNetworkCanConnectAgain() async throws {
        let h = Harness()
        h.mac.caps.localTransfer = true
        await h.pair()
        let id = h.mac.macId
        await eventually("auto-connect after sync") { h.mac.count(DirectRequest.type) == 1 }
        await h.engine.handleNetworkPathChanged(satisfied: true, interfaceFingerprint: "wifi")
        let data = Data("attachment".utf8)
        let file = asset(size: data.count)
        h.mac.register(asset: file.assetId, data: data)
        let download = Task { try await h.engine.download(macId: id, asset: file) { _ in } }
        await eventually("download joins auto-connect") { await h.engine.directAttempts[id]?.waiters.count == 2 }
        await h.advance(until: { h.mac.count(AssetGet.type) == 1 }, limit: 6)
        let url = try await download.value
        XCTAssertEqual(try Data(contentsOf: url), data)
        let cached = try await h.engine.download(macId: id, asset: file) { _ in }
        XCTAssertEqual(cached, url)
        let noPath = await h.engine.ensureDirect(id)
        XCTAssertFalse(noPath)
        XCTAssertEqual(h.mac.count(DirectRequest.type), 1)
        await h.engine.handleNetworkPathChanged(satisfied: true, interfaceFingerprint: "vpn")
        await eventually("try on the new interface") { h.mac.count(DirectRequest.type) == 2 }
        await h.pass(seconds: 5)
        let result = await h.engine.ensureDirect(id)
        XCTAssertFalse(result)
    }

    func testPageDoesNotSwitchToTheBrokerAfterADirectTimeout() async throws {
        let h = Harness()
        h.mac.caps.localTransfer = true
        await h.pair()
        await eventually("auto-connect after sync") { h.mac.count(DirectRequest.type) == 1 }
        await h.pass(seconds: 5)
        await eventually("failed path remembered") { await h.engine.unreachable.contains(h.mac.macId) }
        let page = Task { try await h.engine.openLocalPreview(macId: h.mac.macId, broker: false) }
        await eventually("explicit retry") { h.mac.count(DirectRequest.type) == 2 }
        await h.pass(seconds: 5)
        do {
            _ = try await page.value
            XCTFail("no connection was offered")
        } catch LocalPreviewError.noDirectPath {}
        XCTAssertEqual(h.mac.count(PreviewStart.type), 0)
        XCTAssertEqual(h.mac.count(PreviewData.type), 0)
    }

    func testPageOnAnOlderMacDoesNotSendNewCommands() async throws {
        let h = Harness()
        await h.pair()
        do {
            _ = try await h.engine.openLocalPreview(macId: h.mac.macId, broker: true)
            XCTFail("older Mac cannot forward a page")
        } catch LocalPreviewError.unsupported {}
        XCTAssertEqual(h.mac.count(PreviewStart.type), 0)
        XCTAssertEqual(h.mac.count(DirectRequest.type), 0)
    }

    func testASmallAssetIsFetchedInOneChunkAndCached() async throws {
        let h = Harness()
        await h.pair()
        let data = randomData(10_000)
        let ref = asset(size: data.count)
        h.mac.register(asset: ref.assetId, data: data)

        let seen = Counter()
        let url = try await h.engine.download(macId: h.mac.macId, asset: ref) { seen.record($0) }
        XCTAssertEqual(try Data(contentsOf: url), data)
        XCTAssertEqual(seen.last, 1)

        let again = try await h.engine.download(macId: h.mac.macId, asset: ref) { _ in }
        XCTAssertEqual(again, url)
        XCTAssertEqual(h.mac.count(AssetGet.type), 1, "the second call is served from the cache")
    }

    func testALargeAssetComesInWindowsOfEightChunks() async throws {
        let h = Harness()
        await h.pair()
        let data = randomData(Wire.assetChunkBytes * 19 - 1234)
        let ref = asset(size: data.count)
        h.mac.register(asset: ref.assetId, data: data)

        let seen = Counter()
        let url = try await h.engine.download(macId: h.mac.macId, asset: ref) { seen.record($0) }
        XCTAssertEqual(try Data(contentsOf: url), data)
        let gets = try h.mac.received(AssetGet.type).map { try $0.body(as: AssetGet.self) }
        XCTAssertEqual(gets.map(\.from), [0, 8, 16])
        XCTAssertTrue(gets.allSatisfy { $0.count == 8 })
        XCTAssertEqual(seen.values, seen.values.sorted(), "progress never goes backwards")
        XCTAssertEqual(seen.last, 1)
    }

    func testAChecksumMismatchFailsAndStoresNothing() async throws {
        let h = Harness()
        await h.pair()
        let data = randomData(5_000)
        let ref = asset(size: data.count)
        h.mac.register(asset: ref.assetId, data: data)
        h.mac.corruptAssetChecksum = true
        do {
            _ = try await h.engine.download(macId: h.mac.macId, asset: ref) { _ in }
            XCTFail("expected an error")
        } catch {
            XCTAssertEqual(error as? BackendError, .invalid("Checksum mismatch."))
        }
        let path = await h.engine.cachedAssetURL(ref.assetId).path
        XCTAssertFalse(FileManager.default.fileExists(atPath: path))
    }

    func testAnUnknownAssetIsReportedByTheMac() async throws {
        let h = Harness()
        await h.pair()
        do {
            _ = try await h.engine.download(macId: h.mac.macId, asset: asset(size: 100)) { _ in }
            XCTFail("expected an error")
        } catch {
            XCTAssertEqual(error as? BackendError, .unavailable("notFound"))
        }
    }

    func testAnAssetMarkedTooLargeIsNotRequested() async throws {
        let h = Harness()
        await h.pair()
        do {
            _ = try await h.engine.download(macId: h.mac.macId, asset: asset(size: 20_000_000, tooLarge: true)) { _ in }
            XCTFail("expected an error")
        } catch {
            XCTAssertEqual(error as? BackendError, .tooLarge)
        }
        XCTAssertEqual(h.mac.count(AssetGet.type), 0)
    }

    func testDownloadWhileTheMacIsOfflineFailsAtOnce() async throws {
        let h = Harness()
        await h.pair()
        await h.mac.publishPresence(online: false)
        await eventually("offline") { await h.state().macs.first?.link == .macOffline }
        do {
            _ = try await h.engine.download(macId: h.mac.macId, asset: asset(size: 100)) { _ in }
            XCTFail("expected an error")
        } catch {
            XCTAssertEqual(error as? BackendError, .macOffline)
        }
    }

    func testTwoWaitersShareOneTransfer() async throws {
        let h = Harness()
        await h.pair()
        let data = randomData(Wire.assetChunkBytes * 3)
        let ref = asset(size: data.count)
        h.mac.register(asset: ref.assetId, data: data)
        async let first = h.engine.download(macId: h.mac.macId, asset: ref) { _ in }
        async let second = h.engine.download(macId: h.mac.macId, asset: ref) { _ in }
        let urls = try await [first, second]
        XCTAssertEqual(urls[0], urls[1])
        XCTAssertEqual(h.mac.count(AssetGet.type), 1)
    }

    func testALostWindowIsAskedForAgainOnceThenTimesOut() async throws {
        let h = Harness()
        await h.pair()
        let ref = asset(size: 100)
        h.mac.register(asset: ref.assetId, data: randomData(100))
        h.mac.dropAssetGets = 2
        let task = Task { try await h.engine.download(macId: h.mac.macId, asset: ref) { _ in } }
        await eventually("first get") { h.mac.count(AssetGet.type) == 1 }
        await h.advance(until: { h.mac.count(AssetGet.type) == 2 }, "the retry")
        await h.advance(until: { task.isCancelled || h.clock.sleeperCount == 0 }, step: 5, limit: 60, "the final timeout")
        do {
            _ = try await task.value
            XCTFail("expected a timeout")
        } catch {
            XCTAssertEqual(error as? BackendError, .timedOut)
        }
    }

    func testALostWindowIsRecoveredByTheRetry() async throws {
        let h = Harness()
        await h.pair()
        let data = randomData(Wire.assetChunkBytes + 10)
        let ref = asset(size: data.count)
        h.mac.register(asset: ref.assetId, data: data)
        h.mac.dropAssetGets = 1
        let task = Task { try await h.engine.download(macId: h.mac.macId, asset: ref) { _ in } }
        await eventually("first get") { h.mac.count(AssetGet.type) == 1 }
        await h.advance(until: { h.mac.count(AssetGet.type) == 2 }, "the retry")
        let url = try await task.value
        XCTAssertEqual(try Data(contentsOf: url), data)
    }

    func testCancellingTheWaiterFailsItWithoutBreakingTheEngine() async throws {
        let h = Harness()
        await h.pair()
        let ref = asset(size: 100)
        h.mac.register(asset: ref.assetId, data: randomData(100))
        h.mac.dropAssetGets = 1
        let task = Task { try await h.engine.download(macId: h.mac.macId, asset: ref) { _ in } }
        await eventually("get") { h.mac.count(AssetGet.type) == 1 }
        task.cancel()
        do {
            _ = try await task.value
            XCTFail("expected cancellation")
        } catch {
            XCTAssertEqual(error as? BackendError, .cancelled)
        }
        // A later request for the same asset starts fresh and works.
        let url = try await h.engine.download(macId: h.mac.macId, asset: ref) { _ in }
        XCTAssertEqual(try Data(contentsOf: url).count, 100)
    }

    func testTheMacGoingOfflineFailsRunningDownloads() async throws {
        let h = Harness()
        await h.pair()
        let ref = asset(size: 100)
        h.mac.register(asset: ref.assetId, data: randomData(100))
        h.mac.dropAssetGets = 1
        let task = Task { try await h.engine.download(macId: h.mac.macId, asset: ref) { _ in } }
        await eventually("get") { h.mac.count(AssetGet.type) == 1 }
        await h.mac.publishPresence(online: false)
        do {
            _ = try await task.value
            XCTFail("expected an error")
        } catch {
            XCTAssertEqual(error as? BackendError, .macOffline)
        }
    }

    // MARK: uploads

    func testAnUploadArrivesIntactInWindowsOfAcknowledgements() async throws {
        let h = Harness()
        let request = await pairedWithRequest(h)
        let data = randomData(Wire.assetChunkBytes * 5 + 77)
        let seen = Counter()
        let id = try await h.engine.upload(
            macId: h.mac.macId, requestId: request.id,
            source: UploadSource(name: "log.txt", mime: "text/plain", data: data, isImage: false)
        ) { seen.record($0) }
        let stored = try XCTUnwrap(h.mac.uploaded(id))
        XCTAssertEqual(stored.name, "log.txt")
        XCTAssertEqual(stored.data, data)
        XCTAssertEqual(h.mac.count(UploadChunk.type), 6)
        XCTAssertEqual(seen.last, 1)
        let begin = try h.mac.received(UploadBegin.type)[0].body(as: UploadBegin.self)
        XCTAssertEqual(begin.chunks, 6)
        XCTAssertEqual(begin.sha256, SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined())
        XCTAssertEqual(begin.scope.requestId, request.id)
    }

    func testASmallUploadIsOneChunk() async throws {
        let h = Harness()
        let request = await pairedWithRequest(h)
        let id = try await h.engine.upload(
            macId: h.mac.macId, requestId: request.id,
            source: UploadSource(name: "a.png", mime: "image/png", data: Data([1, 2, 3]), isImage: true)
        ) { _ in }
        XCTAssertEqual(h.mac.uploaded(id)?.data, Data([1, 2, 3]))
        XCTAssertEqual(h.mac.count(UploadChunk.type), 1)
    }

    func testUploadsAreRefusedLocallyWhenTheyCannotWork() async throws {
        let h = Harness()
        let request = await pairedWithRequest(h)
        let tooBig = UploadSource(name: "big", mime: "x/y", data: Data(count: Wire.maxAssetBytes + 1), isImage: false)
        let empty = UploadSource(name: "empty", mime: "x/y", data: Data(), isImage: false)
        let ok = UploadSource(name: "ok", mime: "x/y", data: Data([1]), isImage: false)
        for (label, source, requestId, expected) in [
            ("too big", tooBig, request.id, BackendError.tooLarge),
            ("empty", empty, request.id, .tooLarge),
            ("unknown request", ok, "nope", .unknownRequest),
        ] {
            do {
                _ = try await h.engine.upload(macId: h.mac.macId, requestId: requestId, source: source) { _ in }
                XCTFail("\(label): expected an error")
            } catch {
                XCTAssertEqual(error as? BackendError, expected, label)
            }
        }
        XCTAssertEqual(h.mac.count(UploadBegin.type), 0)
    }

    func testTheMacRefusingAnUploadSurfacesItsReason() async throws {
        let h = Harness()
        let request = await pairedWithRequest(h)
        h.mac.uploadError = "tooLarge"
        do {
            _ = try await h.engine.upload(
                macId: h.mac.macId, requestId: request.id, source: UploadSource(name: "a", mime: "x/y", data: Data([1]), isImage: false)
            ) { _ in }
            XCTFail("expected an error")
        } catch {
            XCTAssertEqual(error as? BackendError, .tooLarge)
        }
        h.mac.uploadError = "gone"
        do {
            _ = try await h.engine.upload(
                macId: h.mac.macId, requestId: request.id, source: UploadSource(name: "a", mime: "x/y", data: Data([1]), isImage: false)
            ) { _ in }
            XCTFail("expected an error")
        } catch {
            XCTAssertEqual(error as? BackendError, .unknownRequest)
        }
    }

    func testAnUnansweredUploadTimesOut() async throws {
        let h = Harness()
        let request = await pairedWithRequest(h)
        h.mac.ignoreUploads = true
        let task = Task {
            try await h.engine.upload(
                macId: h.mac.macId, requestId: request.id, source: UploadSource(name: "a", mime: "x/y", data: Data([1]), isImage: false)
            ) { _ in }
        }
        await eventually("begin") { h.mac.count(UploadBegin.type) == 1 }
        await h.advance(until: { h.clock.sleeperCount == 0 }, step: 5, limit: 60, "the acknowledgement timeout")
        do {
            _ = try await task.value
            XCTFail("expected a timeout")
        } catch {
            XCTAssertEqual(error as? BackendError, .timedOut)
        }
    }
}

private actor ExportGate {
    private(set) var isHolding = false
    private var waiter: CheckedContinuation<Void, Never>?

    func hold() async {
        isHolding = true
        await withCheckedContinuation { waiter = $0 }
    }

    func release() {
        waiter?.resume()
        waiter = nil
        isHolding = false
    }
}

/// Collects progress callbacks from any thread.
final class Counter: @unchecked Sendable {
    private let lock = NSLock()
    private var all: [Double] = []

    func record(_ value: Double) { lock.withLock { all.append(value) } }
    var values: [Double] { lock.withLock { all } }
    var last: Double? { values.last }
}
