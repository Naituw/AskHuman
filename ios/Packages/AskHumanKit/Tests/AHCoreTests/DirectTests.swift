import CryptoKit
import Network
import XCTest
@testable import AHCore
@testable import AHProtocol
import AHStore
import AHTransport

private extension DirectStream {
    func read(_ count: Int) async throws -> Data {
        var data = Data()
        while data.count < count { data.append(try await readSome(maxLength: count - data.count)) }
        return data
    }
}

/// An in-process byte stream for exercising the same framing and dispatch without a listener.
actor MemoryStream: DirectStream {
    let incoming: (stream: AsyncStream<Data>, continuation: AsyncStream<Data>.Continuation)
    let output: AsyncStream<Data>.Continuation
    var buffer = Data()

    init(_ incoming: (stream: AsyncStream<Data>, continuation: AsyncStream<Data>.Continuation), _ output: AsyncStream<Data>.Continuation) {
        self.incoming = incoming
        self.output = output
    }

    static func pair() -> (MemoryStream, MemoryStream) {
        let a = AsyncStream<Data>.makeStream(), b = AsyncStream<Data>.makeStream()
        return (MemoryStream(a, b.continuation), MemoryStream(b, a.continuation))
    }

    func readSome(maxLength: Int) async throws -> Data {
        var iterator = incoming.stream.makeAsyncIterator()
        if buffer.isEmpty {
            guard let bytes = await iterator.next() else { throw BackendError.macOffline }
            buffer.append(bytes)
        }
        let count = min(maxLength, buffer.count)
        defer { buffer.removeFirst(count) }
        return Data(buffer.prefix(count))
    }

    func write(_ bytes: Data) async throws {
        guard case .enqueued = output.yield(bytes) else { throw BackendError.macOffline }
    }

    nonisolated func cancel() {
        incoming.continuation.finish()
        output.finish()
    }
}

/// Hold the first write in progress until both lanes have queued behind it.
private struct GatedStream: DirectStream {
    let base: any DirectStream
    let started = AsyncStream<Void>.makeStream()
    let gate = AsyncStream<Void>.makeStream()

    func readSome(maxLength: Int) async throws -> Data { try await base.readSome(maxLength: maxLength) }
    func write(_ bytes: Data) async throws {
        started.continuation.finish()
        for await _ in gate.stream {}
        try await base.write(bytes)
    }
    func cancel() {
        // A released writer must already observe the cancelled transport.
        base.cancel()
        gate.continuation.finish()
    }
}

private extension PhoneEngine {
    func exhaustBrokerBudget() {
        bucket = TokenBucket(rate: 1, burst: 1, now: clock.now().timeIntervalSince1970)
        _ = bucket.take(now: clock.now().timeIntervalSince1970)
    }

    func setAutoDirect(_ enabled: Bool) { autoDirect = enabled }

    func trackUpload(_ id: String, macId: String) {
        uploadOwners[id] = macId
        uploadBegins[id] = UploadBegin(uploadId: id, name: "file.bin", mime: "application/octet-stream",
                                      size: 1, chunks: 1, sha256: String(repeating: "0", count: 64), scope: UploadScope())
    }

    func finishPromotingHTML(_ macId: String, id: String, socket: DirectSocket, late: HtmlChunk) async {
        let key = DownloadKey(assetId: late.assetId, variant: .original)
        XCTAssertNotNil(downloads[key]?.html)
        finishDirect(macId, id: id, socket: socket)
        XCTAssertNil(downloads[key]?.html)
        XCTAssertNil(timers[timerKey(key)])
        await onHtmlChunk(macId, late, data: Data([0, 0, 16, 0]) + Data(repeating: 1, count: 32))
    }

    func trackDownload(_ key: DownloadKey, macId: String, html: Bool = false) {
        downloads[key] = Download(macId: macId, assetId: key.assetId, html: html ? HtmlDownload() : nil)
    }

    func waitingForManifest(_ key: DownloadKey) -> Bool {
        downloads[key]?.html?.ticket.isEmpty == false
    }

    func reserveHydration(_ macId: String, epoch: String) async -> [String] {
        let items = (0..<32).map { _ in summarize(sampleAsk()) }
        await onInboxSnapshot(macId, InboxSnapshot(epoch: epoch, rev: 1, items: items))
        return items.map(\.id)
    }

    func installForWriteFailure(_ socket: DirectSocket, id: String) {
        directSockets[id] = socket
        publish()
        socket.close()
    }
}

final class DirectTests: XCTestCase {
    /// Accept only on IPv4. The non-listening IPv6 candidate must not prevent the IPv4 proof.
    private func loopback(persistent: Bool = false, keepalive: Double = 10, timeout: Double = 5) async throws -> (DirectSocket, NWConnection) {
        let params = NWParameters.tcp
        params.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: .any)
        let listener = try NWListener(using: params)
        defer { listener.cancel() }
        let ports = AsyncThrowingStream<UInt16, Error>.makeStream()
        let peers = AsyncStream<NWConnection>.makeStream()
        listener.stateUpdateHandler = { state in
            switch state {
            case .ready: ports.continuation.yield(listener.port!.rawValue)
            case .failed(let error): ports.continuation.finish(throwing: error)
            case .cancelled: ports.continuation.finish()
            default: break
            }
        }
        listener.newConnectionHandler = { peers.continuation.yield($0) }
        listener.start(queue: .global())
        let deadline = DispatchWorkItem {
            listener.cancel()
            peers.continuation.finish()
        }
        DispatchQueue.global().asyncAfter(deadline: .now() + 5, execute: deadline)
        defer { deadline.cancel() }
        var portsIterator = ports.stream.makeAsyncIterator()
        let port = try unwrap(try await portsIterator.next())
        let key = Bytes.random(32)
        let offer = DirectOffer(id: Bytes.newId(), hosts: ["::1", "127.0.0.1"], port: port, secret: Bytes.b64u(key))
        async let client = persistent
            ? DirectSocket.connectDirectMode(endpoints: [.host("::1", port), .fixedHost("127.0.0.1", port)],
                                             allowLoopback: true, keepaliveInterval: keepalive, readTimeout: timeout)?.socket
            : DirectSocket.connect(offer, allowLoopback: true, keepaliveInterval: keepalive, readTimeout: timeout)
        var peerIterator = peers.stream.makeAsyncIterator()
        let peer = try unwrap(await peerIterator.next())
        peer.start(queue: .global())
        addTeardownBlock { peer.cancel() }
        if persistent { return (try unwrap(await client), peer) }
        let aad = Data(offer.id.utf8)
        let proof = try await peer.read(16)
        XCTAssertEqual(AHCrypto.open(key: key, nonce: Data(repeating: 0, count: 12), aad: aad, ciphertext: proof), Data())
        try await peer.write(AHCrypto.seal(key: key, nonce: Data(repeating: 1, count: 12), aad: aad, plaintext: Data()))
        return (try unwrap(await client), peer)
    }

    func testDirectTCPPersistentPortStartsWithLengthAndNoProof() async throws {
        let (socket, peer) = try await loopback(persistent: true)
        defer { socket.close() }
        try await socket.send(Data([1, 2, 3]), priority: .high)
        let frame = try await peer.read(7)
        XCTAssertEqual(frame, Data([0, 0, 0, 3, 1, 2, 3]))
    }

    func testDirectTCPHeartbeatAndReadTimeout() async throws {
        let (socket, peer) = try await loopback(keepalive: 0.05, timeout: 0.2)
        defer { socket.close() }
        try await exerciseHeartbeat(socket, peer: peer)
    }

    private func exerciseHeartbeat(_ socket: DirectSocket, peer: any DirectStream) async throws {
        let heartbeat = try await peer.read(4)
        XCTAssertEqual(heartbeat, Data(repeating: 0, count: 4))
        try await peer.write(heartbeat + Data([0, 0, 0, 1, 42]))
        let frame = try await socket.receive()
        XCTAssertEqual(frame, Data([42]))
        let started = ContinuousClock.now
        do {
            _ = try await socket.receive()
            XCTFail("A silent peer must time out")
        } catch BackendError.macOffline {
            XCTAssertGreaterThanOrEqual(started.duration(to: .now), .milliseconds(150))
        }
    }

    func testDirectIdleTimeoutRestartsOnPartialReads() async throws {
        let (stream, peer) = MemoryStream.pair()
        let socket = DirectSocket(connection: stream, readTimeout: 0.3)
        defer { socket.close() }
        let part = Data(repeating: 17, count: 32_768)
        try await peer.write(Data([0, 2, 128, 0]))
        let receive = Task { try await socket.receive() }
        for _ in 0..<5 {
            try await Task.sleep(for: .milliseconds(90))
            try await peer.write(part)
        }
        let frame = try await receive.value
        XCTAssertEqual(frame, Data(repeating: 17, count: 5 * part.count))
        try await peer.write(Data([0, 0, 0, 2, 1]))
        do {
            _ = try await socket.receive()
            XCTFail("An incomplete frame must time out when the stream goes silent")
        } catch BackendError.macOffline {}
    }

    func testDirectWriteWatchdogFailsBlockedWriter() async throws {
        let (stream, _) = MemoryStream.pair()
        let socket = DirectSocket(connection: GatedStream(base: stream), readTimeout: 0.1)
        do {
            try await socket.send(Data([1]), priority: .high)
            XCTFail("A stalled write must close the socket")
        } catch BackendError.macOffline {}
    }

    func testDirectTCPPriority() async throws {
        let (socket, peer) = try await loopback()
        defer { socket.close() }
        try await exercisePriority(writer: peer, reader: socket, close: false)
    }

    func testDirectWriterAndHeartbeat() async throws {
        let (stream, peer) = MemoryStream.pair()
        let socket = DirectSocket(connection: stream, keepaliveInterval: 0.05, readTimeout: 0.2)
        defer { socket.close() }
        try await socket.send(Data([1]), priority: .high)
        _ = try await peer.read(5)
        try await exerciseHeartbeat(socket, peer: peer)
    }

    func testDirectQueuedPriorityAndClose() async throws {
        for close in [false, true] {
            let (stream, peer) = MemoryStream.pair()
            try await exercisePriority(writer: stream, reader: DirectSocket(connection: peer), close: close)
        }
    }

    private func exercisePriority(writer: any DirectStream, reader: DirectSocket, close: Bool) async throws {
        let gated = GatedStream(base: writer)
        let socket = DirectSocket(connection: gated)
        defer { socket.close(); reader.close() }
        let first = Task { try await socket.send(Data([0]), priority: .bulk) }
        for await _ in gated.started.stream {}
        var sends = [first]
        for byte in UInt8(1)...4 {
            sends.append(Task { try await socket.send(Data([byte]), priority: byte <= 2 ? .bulk : .high) })
            await eventually("queued frame") { await socket.pendingWrites == Int(byte) }
        }
        if close { socket.close() } else { gated.gate.continuation.finish() }
        for task in sends {
            do {
                try await task.value
                XCTAssertFalse(close)
            } catch BackendError.macOffline { XCTAssertTrue(close) }
        }
        if !close {
            for byte: UInt8 in [0, 3, 4, 1, 2] {
                let received = try await reader.receive()
                XCTAssertEqual(received, Data([byte]))
            }
        }
    }

    func testDirectTCPFullTraffic() async throws {
        let (socket, peer) = try await loopback()
        try await exerciseTraffic(socket, peer: peer)
    }

    func testDirectFullTraffic() async throws {
        let (stream, peer) = MemoryStream.pair()
        try await exerciseTraffic(DirectSocket(connection: stream), peer: peer)
    }

    private struct Sender {
        let h: Harness
        let remote: DirectSocket
        let record: PairingRecord
        var id: String { h.mac.macId }

        init(_ h: Harness, _ remote: DirectSocket) throws {
            self.h = h
            self.remote = remote
            record = try XCTUnwrap(h.vault.pairing(macId: h.mac.macId))
        }

        func frame<M: WireMessage>(_ body: M, blob: Data? = nil) throws -> Data {
            let scope = EnvelopeScope.topic(Wire.topicDown(user: h.mac.user, phoneId: h.phoneId))
            let frame: Data
            if let blob {
                let head = try Plain(blobHeader: body, nowMs: h.clock.nowMs())
                frame = try XCTUnwrap(AHEnvelope.sealBlob(key: record.m2p, scope: scope, sender: id,
                                                         kid: record.kid, head: head, bytes: blob))
            } else {
                frame = try Plain(body, nowMs: h.clock.nowMs()).sealed(key: record.m2p, scope: scope,
                    sender: id, kid: record.kid, format: .binary)
            }
            return frame
        }

        func sendRaw(_ asset: AssetRef, bytes: Data) async throws {
            let sha = SHA256.hash(data: bytes).map { String(format: "%02x", $0) }.joined()
            for index in 0...1 {
                let chunk = AssetChunk(assetId: asset.assetId, index: UInt64(index), total: 2, size: asset.size,
                                       sha256: index == 0 ? sha : nil, variant: nil, data: "")
                try await down(chunk, blob: index == 0 ? bytes.prefix(Wire.assetChunkBytes) : bytes.suffix(1))
            }
        }

        func openUp(_ data: Data) throws -> Plain {
            let scope = EnvelopeScope.topic(Wire.topicUp(user: h.mac.user, macId: id))
            let opened = try AHEnvelope.openMessage(key: record.p2m, scope: scope, frame: AHEnvelope.parseFrame(data))
            switch opened {
            case .message(let message): return message
            case .blob(let head, _): return head
            }
        }

        func down<M: WireMessage>(_ body: M, blob: Data? = nil, duplicate: Bool = false) async throws {
            let frame = try frame(body, blob: blob)
            try await remote.send(frame, priority: .high)
            if duplicate { try await remote.send(frame, priority: .high) }
        }
    }

    private func exerciseTraffic(_ socket: DirectSocket, peer: any DirectStream) async throws {
        let h = Harness()
        h.mac.caps.localTransfer = true
        h.mac.caps.htmlBlocks = true
        h.mac.caps.batchNoteAck = true
        await h.pair()
        let id = h.mac.macId
        await eventually("auto-connect") { h.mac.count(DirectRequest.type) == 1 }
        // Start an HTML manifest on the broker, then deliver its response after direct connects.
        let first = try unwrap(await h.engine.directAttempts[id])
        await h.engine.finishDirect(id, id: first.id, socket: nil)
        let old = AssetRef(assetId: Bytes.newId(), name: "old.html", size: UInt64(Wire.assetChunkBytes + 1),
                           mime: "text/html", isImage: false)
        let pending = Task { try await h.engine.download(macId: id, asset: old) { _ in } }
        defer { pending.cancel() }
        await eventually("broker manifest") { h.mac.count(HtmlGet.type) == 1 }
        let manifest = try XCTUnwrap(h.mac.received(HtmlGet.type).first).body(as: HtmlGet.self)
        let retry = Task { await h.engine.ensureDirect(id, explicit: true) }
        await eventually("explicit reconnect") { h.mac.count(DirectRequest.type) == 2 }
        let attempt = try unwrap(await h.engine.directAttempts[id])
        let remote = DirectSocket(connection: peer, readTimeout: 3)
        let sender = try Sender(h, remote)
        defer { remote.close(); socket.close() }
        await h.engine.exhaustBrokerBudget()
        let brokerCount = h.broker.log.count
        let ledger = await h.engine.trafficLedger
        var states = h.engine.states.makeAsyncIterator()
        let html = HtmlChunk(assetId: old.assetId, ticket: manifest.ticket, index: 0, total: 1,
                             deflated: false, sha256: String(repeating: "0", count: 64))
        await h.engine.finishPromotingHTML(id, id: attempt.id, socket: socket, late: html)
        _ = await retry.value
        let connected = await states.next()
        XCTAssertEqual(connected?.macs.first?.directConnected, true)

        @discardableResult
        func up(_ type: String, blob: Data? = nil) async throws -> Plain {
            let data = try await remote.receive()
            XCTAssertNotEqual(data.first, 0x7b)
            let scope = EnvelopeScope.topic(Wire.topicUp(user: h.mac.user, macId: id))
            let opened = try AHEnvelope.openMessage(key: sender.record.p2m, scope: scope, frame: AHEnvelope.parseFrame(data))
            let plain: Plain
            switch opened {
            case .message(let message): plain = message; XCTAssertNil(blob)
            case .blob(let head, let bytes): plain = head; XCTAssertEqual(bytes, blob)
            }
            XCTAssertEqual(plain.t, type)
            return plain
        }

        let promoted = try await up(AssetGet.type).body(as: AssetGet.self)
        XCTAssertEqual(promoted.assetId, old.assetId)
        try await sender.down(html, blob: Data([0, 0, 16, 0]) + Data(repeating: 1, count: 32))
        try await sender.down(AssetError(assetId: old.assetId, reason: "changed"))
        // The retired ticket must not cause a range request ahead of the next receipt.
        let ask = sampleAsk()
        var note = sampleAsk()
        note.ask?.isNote = true
        try await sender.down(RequestNew(rev: 1, request: ask, full: true), duplicate: true)
        try await up(RequestAck.type)
        let promotedBytes = Data(repeating: 42, count: Int(old.size))
        try await sender.sendRaw(old, bytes: promotedBytes)
        let promotedURL = try await pending.value
        XCTAssertEqual(try Data(contentsOf: promotedURL), promotedBytes)
        try await sender.down(RequestNew(rev: 2, request: note, full: true))
        try await up(RequestAck.type)
        let inbox = await states.next()
        XCTAssertEqual(inbox?.inbox.count, 2)
        _ = try await h.engine.submitNoteAckBatch(macId: id, requestIds: [note.id])
        try await up(NoteAckBatch.type)
        _ = try await h.engine.submitAnswer(macId: id, requestId: ask.id, action: "send", answers: [AnswerItem(q: 0, sel: [0])])
        try await up(AnswerSubmit.type)
        await h.engine.watch(macId: id, agentKey: "agent", open: true)
        try await up(WatchOpen.type)
        _ = await states.next()
        try await sender.down(WatchFrame(agentKey: "agent", seq: 1, frame: .object(["text": .string("hello")])))
        let watched = await states.next()
        XCTAssertEqual(watched?.watches.values.first?.seq, 1)
        let bytes = Data(repeating: 33, count: Wire.assetChunkBytes + 1)
        let sha = SHA256.hash(data: bytes).map { String(format: "%02x", $0) }.joined()
        var asset = AssetRef(assetId: Bytes.newId(), name: "page.html", size: UInt64(bytes.count),
                             mime: "text/html", isImage: false, sha256: sha)
        let download = Task { try await h.engine.download(macId: id, asset: asset) { _ in } }
        defer { download.cancel() }
        let raw = try await up(AssetGet.type).body(as: AssetGet.self)
        XCTAssertEqual(raw.assetId, asset.assetId)
        try await sender.sendRaw(asset, bytes: bytes)
        let url = try await download.value
        XCTAssertEqual(try Data(contentsOf: url), bytes)
        asset.assetId = Bytes.newId()
        let cached = try await h.engine.download(macId: id, asset: asset) { _ in }
        XCTAssertEqual(try Data(contentsOf: cached), bytes)
        let part = Data([5, 6, 7])
        let sent = await h.engine.sendUploadChunk(Bytes.newId(), index: 0, bytes: part, to: id)
        XCTAssertTrue(sent)
        try await up(UploadChunk.type, blob: part)
        let page = try await h.engine.openLocalPreview(macId: id, broker: false)
        let start = try await up(PreviewStart.type).body(as: PreviewStart.self)
        try await sender.down(PreviewReady(id: start.id))
        var events = page.events.makeAsyncIterator()
        guard case .ready? = await events.next() else { return XCTFail("page not ready") }
        let forwarded = await page.send(part)
        XCTAssertTrue(forwarded)
        try await up(PreviewData.type, blob: part)
        try await sender.down(PreviewData(id: start.id, seq: 0), blob: part)
        guard case .data(let reply)? = await events.next() else { return XCTFail("missing page reply") }
        XCTAssertEqual(part, reply)
        let final = await h.state()
        XCTAssertEqual(final.macs.first?.directConnected, true)
        XCTAssertEqual(h.broker.log.count, brokerCount)
        let after = await h.engine.trafficLedger
        XCTAssertEqual(after, ledger)

        try await remote.send(Data([0xff]), priority: .high)
        await eventually("invalid frame drops the socket") { await h.state().macs.first?.directConnected == false }
        let refused = await page.send(part)
        XCTAssertFalse(refused)
        XCTAssertEqual(h.mac.count(PreviewData.type), 0)
    }

    func testDirectPageFailureNeverPublishesItsBytes() async throws {
        let h = Harness()
        h.mac.caps.localTransfer = true
        await h.pair()
        let id = h.mac.macId
        await eventually("auto-connect") { h.mac.count(DirectRequest.type) == 1 }
        let attempt = try unwrap(await h.engine.directAttempts[id])
        let (stream, peer) = MemoryStream.pair()
        let socket = DirectSocket(connection: stream)
        await h.engine.finishDirect(id, id: attempt.id, socket: socket)
        let brokerPage = try await h.engine.openLocalPreview(macId: id, broker: true)
        let brokerID = try unwrap(await h.engine.pages[id]?.id)
        await h.engine.readyPage(id, id: brokerID)
        let count = h.broker.log.count
        let published = await brokerPage.send(Data([4, 5]))
        XCTAssertTrue(published)
        XCTAssertEqual(h.broker.log.count, count + 1)
        await brokerPage.close()

        let page = try await h.engine.openLocalPreview(macId: id, broker: false)
        let pageID = try unwrap(await h.engine.pages[id]?.id)
        await h.engine.readyPage(id, id: pageID)
        // Fail the output direction while the phone reader is still live.
        stream.output.finish()
        let sent = await page.send(Data([1, 2, 3]))
        XCTAssertFalse(sent)
        let closed = await h.engine.pages[id] == nil
        XCTAssertTrue(closed)
        let record = try XCTUnwrap(h.vault.pairing(macId: id))
        let topic = Wire.topicUp(user: h.mac.user, macId: id)
        for message in h.broker.log.dropFirst(count + 1) where message.topic == topic {
            let opened = try AHEnvelope.openMessage(key: record.p2m, scope: .topic(topic), frame: AHEnvelope.parseFrame(message.payload))
            if case .blob(let head, _) = opened { XCTAssertNotEqual(head.t, PreviewData.type) }
        }
        let state = await h.state()
        XCTAssertEqual(state.macs.first?.directConnected, false)
        peer.cancel()
    }

    func testDirectWriteFailureRechecksDiscardAfterBrokerWait() async throws {
        let h = Harness()
        await h.pair()
        let id = h.mac.macId
        let ask = sampleAsk()
        await h.mac.deliver(ask)
        await eventually("receipt") { h.mac.count(RequestAck.type) == 1 }
        await h.engine.exhaustBrokerBudget()
        let (stream, _) = MemoryStream.pair()
        await h.engine.installForWriteFailure(DirectSocket(connection: stream), id: id)
        let submission = Task {
            try await h.engine.submitAnswer(macId: id, requestId: ask.id, action: "send", answers: [AnswerItem(q: 0, sel: [0])])
        }
        await eventually("failed over") { await h.engine.unreachable.contains(id) }
        let message = try unwrap(await h.engine.transmittingOutboxIds.first)
        await h.engine.discardSubmission(clientMsgId: message)
        await h.advance(until: { await h.engine.transmittingOutboxIds.isEmpty }, limit: 4)
        _ = try await submission.value
        XCTAssertEqual(h.mac.count(AnswerSubmit.type), 0)
    }

    func testDirectTCPWriteFailureFallsBackWithinSend() async throws {
        let (socket, _) = try await loopback()
        try await exerciseFailback(socket)
    }

    func testDirectWriteFailureFallsBackWithinSend() async throws {
        let (stream, _) = MemoryStream.pair()
        try await exerciseFailback(DirectSocket(connection: stream))
    }

    private func exerciseFailback(_ socket: DirectSocket) async throws {
        let h = Harness()
        await h.pair()
        let id = h.mac.macId
        await h.engine.installForWriteFailure(socket, id: id)
        let sent = await h.engine.send(WatchClose(agentKey: "agent"), to: id)
        XCTAssertTrue(sent)
        let state = await h.state()
        XCTAssertEqual(state.macs.first?.directConnected, false)
        let failed = await h.engine.unreachable.contains(id)
        XCTAssertTrue(failed)
        await eventually("same message over MQTT") { h.mac.count(WatchClose.type) == 1 }
    }
}

extension DirectTests {
    private func attach(_ h: Harness, stream: any DirectStream) async throws {
        h.mac.caps.localTransfer = true
        await h.pair()
        let id = h.mac.macId
        await eventually("automatic rendezvous") { h.mac.count(DirectRequest.type) == 1 }
        let attempt = try unwrap(await h.engine.directAttempts[id])
        await h.engine.finishDirect(id, id: attempt.id, socket: DirectSocket(connection: stream))
    }

    func testPreviewTrafficCannotFillBusinessDedupWindow() async throws {
        let h = Harness()
        let (stream, peer) = MemoryStream.pair()
        try await attach(h, stream: stream)
        let remote = DirectSocket(connection: peer)
        defer { remote.close() }
        let sender = try Sender(h, remote)
        let id = h.mac.macId
        let page = try await h.engine.openLocalPreview(macId: id, broker: false)
        let pageID = try unwrap(await h.engine.pages[id]?.id)
        await h.engine.readyPage(id, id: pageID)
        var events = page.events.makeAsyncIterator()
        guard case .ready = await events.next() else {
            return XCTFail("expected preview ready")
        }
        // Drain in bounded batches under the 64-frame stream buffer so scheduling lag cannot
        // trip backpressure and close the page before all dedup-window frames are counted.
        let batchSize = 32
        var inFlight = 0
        for seq in 0...Wire.dedupWindowCount {
            try await sender.down(PreviewData(id: pageID, seq: UInt64(seq)), blob: Data([1]))
            inFlight += 1
            if inFlight == batchSize || seq == Wire.dedupWindowCount {
                for _ in 0..<inFlight {
                    guard case .data = await events.next() else {
                        return XCTFail("preview stopped before seq \(seq)")
                    }
                }
                inFlight = 0
            }
        }
        let request = sampleAsk()
        try await sender.down(RequestNew(rev: 1, request: request, full: true))
        await eventually("fresh request after sustained preview") { await h.state().firstInbox?.requestId == request.id }
        let received = await h.engine.pages[id]?.received
        XCTAssertEqual(received, UInt64(Wire.dedupWindowCount + 1))
        var states = h.engine.states.makeAsyncIterator()
        let published = await states.next()
        XCTAssertEqual(published?.firstInbox?.requestId, request.id)
    }

    func testReadLossRefetchesStrandedRequestAndResyncsEveryStreamOnce() async throws {
        let h = Harness()
        let (stream, peer) = MemoryStream.pair()
        try await attach(h, stream: stream)
        let request = sampleAsk()
        await h.mac.deliver(request, full: false)
        let remote = DirectSocket(connection: peer, readTimeout: 2)
        _ = try await remote.receive()
        let waiting = await h.engine.macs[h.mac.macId]?.fetching
        XCTAssertEqual(waiting, [request.id])
        remote.close()
        await h.advance(until: { await h.state().firstInbox?.view?.id == request.id }, limit: 5)
        await h.advance(until: { h.mac.count(Resync.type) >= 6 }, limit: 5)
        XCTAssertEqual(h.mac.count(RequestGet.type), 1)
        let streams = try h.mac.received(Resync.type).map { try $0.body(as: Resync.self).stream }
        XCTAssertEqual(streams, ["inbox", "agents", "slot", "away", "marks", "follow"])
    }

    func testWriteLossResumesOtherTransfersWithoutRestartingTriggeringUpload() async throws {
        let h = Harness()
        let (stream, peer) = MemoryStream.pair()
        try await attach(h, stream: stream)
        let id = h.mac.macId
        let first = Bytes.newId(), other = Bytes.newId()
        await h.engine.trackUpload(first, macId: id)
        await h.engine.trackUpload(other, macId: id)
        let file = AssetRef(assetId: Bytes.newId(), name: "file.bin", size: 1, mime: "application/octet-stream", isImage: false)
        h.mac.register(asset: file.assetId, data: Data([5]))
        let download = Task { try await h.engine.download(macId: id, asset: file) { _ in } }
        defer { download.cancel() }
        let remote = DirectSocket(connection: peer, readTimeout: 2)
        _ = try await remote.receive()
        stream.output.finish()
        let sent = await h.engine.sendUploadChunk(first, index: 0, bytes: Data([7]), to: id)
        XCTAssertTrue(sent)
        await h.advance(until: { h.mac.count(Resync.type) >= 6 }, limit: 5)
        let restarted = try h.mac.received(UploadBegin.type).map { try $0.body(as: UploadBegin.self).uploadId }
        XCTAssertEqual(restarted, [other])
        XCTAssertEqual(h.mac.count(UploadChunk.type), 1)
        XCTAssertEqual(h.mac.count(AssetGet.type), 1)
        XCTAssertEqual(h.mac.count(Resync.type), 6)
        let url = try await download.value
        XCTAssertEqual(try Data(contentsOf: url), Data([5]))
    }

    func testOfflineDuringDirectTaskCreateNeverRepublishesToBroker() async throws {
        let h = Harness()
        let (stream, _) = MemoryStream.pair()
        let gated = GatedStream(base: stream)
        try await attach(h, stream: gated)
        let id = h.mac.macId
        let command = TaskCreate(clientMsgId: Bytes.newId(), workspaceId: "workspace", agentKind: "codex",
                                 permission: "default", text: "Test")
        let send = Task { await h.engine.send(command, to: id) }
        for await _ in gated.started.stream {}
        await h.mac.publishPresence(online: false)
        let sent = await send.value
        XCTAssertFalse(sent)
        XCTAssertEqual(h.mac.count(TaskCreate.type), 0)
        XCTAssertEqual(h.mac.count(Resync.type), 0)
    }

    func testOlderBrokerSnapshotsCannotRollBackDirectDeltas() async throws {
        let h = Harness()
        let (stream, peer) = MemoryStream.pair()
        try await attach(h, stream: stream)
        let remote = DirectSocket(connection: peer)
        defer { remote.close() }
        let sender = try Sender(h, remote)
        let id = h.mac.macId
        let ask = sampleAsk()
        let agent = sampleAgent("codex:sample")
        await eventually("initial agent snapshot") { await h.engine.macs[id]?.agentsRev == 1 }
        try await sender.down(RequestNew(rev: 1, request: ask, full: true))
        try await sender.down(AgentsDelta(rev: 2, upsert: [agent], remove: []))
        try await sender.down(FollowState(rev: 2, keys: [agent.key], error: nil))
        await eventually("direct deltas") { await h.engine.macs[id]?.followRev == 2 }

        func broker<M: WireMessage>(_ message: M) async throws {
            await h.engine.handle(.message(topic: Wire.topicDown(user: h.mac.user, phoneId: h.phoneId),
                                          payload: try sender.frame(message), retained: false))
        }
        try await broker(InboxSnapshot(epoch: h.mac.epoch, rev: 0, items: []))
        try await broker(AgentsSnapshot(epoch: h.mac.epoch, rev: 1, agents: []))
        try await broker(FollowState(rev: 1, keys: [], error: nil))
        let mac = try unwrap(await h.engine.macs[id])
        XCTAssertEqual(mac.inboxRev, 1)
        XCTAssertEqual(mac.agentsRev, 2)
        XCTAssertEqual(mac.follow, [agent.key])
        let state = await h.state()
        XCTAssertEqual(state.firstInbox?.requestId, ask.id)
        XCTAssertEqual(state.agents.first?.agentKey, agent.key)
        XCTAssertTrue(h.store.history().isEmpty)
        try await broker(InboxSnapshot(epoch: h.mac.epoch, rev: 1, items: []))
        try await broker(AgentsSnapshot(epoch: h.mac.epoch, rev: 2, agents: []))
        let refreshed = await h.state()
        XCTAssertTrue(refreshed.inbox.isEmpty)
        XCTAssertTrue(refreshed.agents.isEmpty)
    }

    func testRendezvousBypassesHydrationAndStartsTimeoutAfterPublication() async throws {
        let h = Harness()
        let id = h.mac.macId
        h.mac.caps.localTransfer = true
        await h.engine.setAutoDirect(false)
        for _ in 0..<32 { await h.mac.deliver(sampleAsk()) }
        await h.pair()
        await eventually("hydration reserved all slots") { await h.engine.macs[id]?.fetching.count ?? 0 > 20 }
        await h.engine.setAutoDirect(true)
        let gate = AsyncStream<Void>.makeStream()
        let started = expectation(description: "publish before the manual clock advances")
        let up = Wire.topicUp(user: h.mac.user, macId: id)
        h.phone.beforePublish = { topic in
            guard topic == up else { return }
            started.fulfill()
            for await _ in gate.stream {}
        }
        await h.mac.sendInboxSnapshot(to: h.phoneId)
        await fulfillment(of: [started], timeout: 3)
        h.phone.beforePublish = nil
        XCTAssertEqual(h.mac.count(DirectRequest.type), 0)
        await h.pass(seconds: 4)
        let pending = await h.engine.directAttempts[id] != nil
        XCTAssertTrue(pending)
        gate.continuation.finish()
        await eventually("rendezvous published") { h.mac.count(DirectRequest.type) == 1 }
        await h.advance(until: { await h.engine.unreachable.contains(id) }, limit: 5)
        await h.advance(until: { await h.state().inbox.allSatisfy { $0.view != nil } }, limit: 15)
    }
}

extension DirectTests {
    func testPathChangeRefetchesAndReplaysUnackedAnswerOnFreshRendezvous() async throws {
        try await exerciseReplay(pathChange: true)
    }

    func testDeadSocketReplaysUnackedAnswerWithSameJournalID() async throws {
        try await exerciseReplay(pathChange: false)
    }

    private func exerciseReplay(pathChange: Bool) async throws {
        let h = Harness()
        let (stream, peer) = MemoryStream.pair()
        try await attach(h, stream: stream)
        let id = h.mac.macId
        await h.engine.handleNetworkPathChanged(satisfied: true, interfaceFingerprint: "wifi")
        let remote = DirectSocket(connection: peer, readTimeout: 2)
        let sender = try Sender(h, remote)
        let ask = sampleAsk(), missing = sampleAsk()
        await h.mac.deliver(ask)
        _ = try await remote.receive()
        let msg = try await h.engine.submitAnswer(macId: id, requestId: ask.id, action: "send", answers: [AnswerItem(q: 0, sel: [0])])
        let original = try sender.openUp(await remote.receive()).body(as: AnswerSubmit.self)
        XCTAssertEqual(original.clientMsgId, msg)
        await h.mac.deliver(missing, full: false)
        _ = try await remote.receive()
        let armed = await h.engine.timers["ack." + msg] != nil
        XCTAssertTrue(armed)
        let waiting = await h.engine.macs[id]?.fetching
        XCTAssertEqual(waiting, [missing.id])

        // Hold the close so no new snapshot can hide the local recovery state.
        let release = AsyncStream<Void>.makeStream()
        defer { release.continuation.finish() }
        let up = Wire.topicUp(user: h.mac.user, macId: id)
        h.phone.beforePublish = { topic in
            if topic == up { for await _ in release.stream {} }
        }
        if pathChange {
            await h.engine.handleNetworkPathChanged(satisfied: true, interfaceFingerprint: "vpn")
        } else {
            remote.close()
        }
        await eventually("close barrier installed") { await h.engine.pendingDirectClose[id] != nil }
        let cleared = await h.engine.macs[id]?.fetching.isEmpty
        let stillArmed = await h.engine.timers["ack." + msg] != nil
        XCTAssertEqual(cleared, true)
        XCTAssertTrue(stillArmed)
        XCTAssertEqual(h.mac.count(AnswerSubmit.type), 0)
        // Keep this new download active while recovery enumerates the interrupted transfers.
        let key = DownloadKey(assetId: Bytes.newId(), variant: .original)
        h.mac.dropAssetGets = 2
        await h.engine.trackDownload(key, macId: id)
        let fresh = Task { await h.engine.requestWindow(key, from: 0) }
        h.phone.beforePublish = nil
        release.continuation.finish()
        await h.advance(until: { h.mac.count(Resync.type) == 6 && h.mac.count(AnswerSubmit.type) == 1 }, limit: 8)
        await fresh.value
        XCTAssertEqual(h.mac.count(AssetGet.type), 1)
        await eventually("refetched and settled before ack timeout") {
            let state = await h.state()
            return state.inbox.count == 1 && state.firstInbox?.view?.id == missing.id
        }
        let replay = try XCTUnwrap(h.mac.received(AnswerSubmit.type).first).body(as: AnswerSubmit.self)
        XCTAssertEqual(replay.clientMsgId, msg)
        XCTAssertEqual(h.mac.count(RequestGet.type), 1)
        let requests = try h.mac.received(DirectRequest.type).map { try $0.body(as: DirectRequest.self) }
        XCTAssertEqual(requests.count, pathChange ? 3 : 2)
        XCTAssertEqual(requests.filter { $0.close == true }.map(\.id), [requests[0].id])
        if pathChange {
            XCTAssertNil(requests.last?.close)
            XCTAssertNotEqual(requests.first?.id, requests.last?.id)
        }
    }

    func testStaleRecoverySnapshotCannotStrandUnacknowledgedReplay() async throws {
        let h = Harness()
        h.mac.ignoreAnswers = true
        let (stream, peer) = MemoryStream.pair()
        try await attach(h, stream: stream)
        let id = h.mac.macId
        let remote = DirectSocket(connection: peer, readTimeout: 2)
        let sender = try Sender(h, remote)
        let ask = sampleAsk()
        // The broker fixture still has revision zero, so its recovery snapshot will be rejected.
        try await sender.down(RequestNew(rev: 1, request: ask, full: true))
        _ = try await remote.receive()
        let msg = try await h.engine.submitAnswer(macId: id, requestId: ask.id, action: "send", answers: [AnswerItem(q: 0, sel: [0])])
        let original = try sender.openUp(await remote.receive()).body(as: AnswerSubmit.self)
        XCTAssertEqual(original.clientMsgId, msg)
        remote.close()
        await h.advance(until: { h.mac.count(Resync.type) == 6 }, limit: 5)
        let replay = try XCTUnwrap(h.mac.received(AnswerSubmit.type).first).body(as: AnswerSubmit.self)
        XCTAssertEqual(replay.clientMsgId, msg)
        let revision = await h.engine.macs[id]?.inboxRev
        XCTAssertEqual(revision, 1)
        await h.advance(until: {
            await h.state().firstInbox?.state == .failed(clientMsgId: msg, reason: "timeout")
        }, limit: PhoneEngine.ackTimeout + 2)
        XCTAssertEqual(h.mac.count(AnswerSubmit.type), 1)
    }

    func testRecoverySnapshotResendsLostReceipts() async throws {
        let h = Harness()
        let (stream, peer) = MemoryStream.pair()
        try await attach(h, stream: stream)
        let remote = DirectSocket(connection: peer, readTimeout: 2)
        let sender = try Sender(h, remote)
        let ask = sampleAsk()
        await h.mac.deliver(ask)
        let ack = try sender.openUp(await remote.receive())
        XCTAssertEqual(ack.t, RequestAck.type)
        await h.engine.markSeen(macId: h.mac.macId, requestId: ask.id)
        let seen = try sender.openUp(await remote.receive())
        XCTAssertEqual(seen.t, RequestSeen.type)
        remote.close()
        await h.advance(until: { h.mac.count(RequestAck.type) == 1 && h.mac.count(RequestSeen.type) == 1 }, limit: 5)
    }

    func testInterruptedUploadPromotesToReplacementSocketAfterBrokerWait() async throws {
        let h = Harness()
        let (stream, _) = MemoryStream.pair()
        try await attach(h, stream: stream)
        let id = h.mac.macId
        let upload = Bytes.newId()
        await h.engine.exhaustBrokerBudget()
        stream.output.finish()
        let chunk = Task { await h.engine.sendUploadChunk(upload, index: 0, bytes: Data([7]), to: id) }
        await eventually("failed direct write") { await h.engine.unreachable.contains(id) }
        let retry = Task { await h.engine.ensureDirect(id, explicit: true) }
        await eventually("replacement rendezvous") { h.mac.count(DirectRequest.type) == 3 }
        let attempt = try unwrap(await h.engine.directAttempts[id])
        let (replacement, peer) = MemoryStream.pair()
        let remote = DirectSocket(connection: peer, readTimeout: 2)
        defer { remote.close() }
        let sender = try Sender(h, remote)
        await h.engine.finishDirect(id, id: attempt.id, socket: DirectSocket(connection: replacement))
        _ = await retry.value
        let baseline = h.broker.log.count
        await h.pass(seconds: 3)
        let sent = await chunk.value
        XCTAssertTrue(sent)
        let frame = try sender.openUp(await remote.receive())
        XCTAssertEqual(try frame.body(as: UploadChunk.self).uploadId, upload)
        XCTAssertEqual(h.mac.count(UploadChunk.type), 0)
        XCTAssertEqual(h.broker.log.count, baseline)
    }

    func testLinkClosePrecedesBothFallbackAndResync() async throws {
        let h = Harness()
        let (stream, peer) = MemoryStream.pair()
        try await attach(h, stream: stream)
        let id = h.mac.macId
        let sender = try Sender(h, DirectSocket(connection: peer))
        let failed = try unwrap(await h.engine.directLinkIds[id])
        let topic = Wire.topicUp(user: h.mac.user, macId: id)
        let start = h.broker.log.count
        stream.output.finish()
        let sent = await h.engine.send(WatchClose(agentKey: "sample"), to: id)
        XCTAssertTrue(sent)
        await h.advance(until: { h.mac.count(Resync.type) == 6 }, limit: 5)
        let messages = try h.broker.log.dropFirst(start).filter { $0.topic == topic }.map { try sender.openUp($0.payload) }
        let close = try XCTUnwrap(messages.first).body(as: DirectRequest.self)
        XCTAssertEqual(close.id, failed)
        XCTAssertEqual(close.close, true)
        XCTAssertEqual(messages.filter { $0.t == DirectRequest.type }.count, 1)
        XCTAssertEqual(messages.filter { $0.t == WatchClose.type }.count, 1)
        XCTAssertEqual(messages.filter { $0.t == Resync.type }.count, 6)
        let finished = await h.engine.pendingDirectClose[id] == nil
        let removed = await h.engine.directLinkIds[id] == nil
        XCTAssertTrue(finished && removed)
    }

    func testInterruptedAssetGetHasOneBrokerOwner() async throws {
        let h = Harness()
        let (stream, _) = MemoryStream.pair()
        try await attach(h, stream: stream)
        let key = DownloadKey(assetId: Bytes.newId(), variant: .preview)
        h.mac.dropAssetGets = 2
        await h.engine.trackDownload(key, macId: h.mac.macId)
        stream.output.finish()
        await h.engine.requestWindow(key, from: 0)
        await h.advance(until: { h.mac.count(Resync.type) == 6 }, limit: 5)
        let gets = try h.mac.received(AssetGet.type).map { try $0.body(as: AssetGet.self) }
        XCTAssertEqual(gets.map(\.assetId), [key.assetId])
        XCTAssertEqual(gets.first?.variant, "preview")
    }

    func testInterruptedUploadBeginAndQueuedTransfersEachFallBackOnce() async throws {
        let h = Harness()
        h.mac.caps.htmlBlocks = true
        h.mac.ignoreUploads = true
        h.mac.dropAssetGets = 2
        let (stream, _) = MemoryStream.pair()
        let gated = GatedStream(base: stream)
        try await attach(h, stream: gated)
        let id = h.mac.macId
        let socket = try unwrap(await h.engine.directSockets[id])
        let first = Bytes.newId(), second = Bytes.newId()
        for upload in [first, second] { await h.engine.trackUpload(upload, macId: id) }
        let raw = DownloadKey(assetId: Bytes.newId(), variant: .original)
        let html = DownloadKey(assetId: Bytes.newId(), variant: .original)
        await h.engine.trackDownload(raw, macId: id)
        await h.engine.trackDownload(html, macId: id, html: true)
        let begin = try unwrap(await h.engine.uploadBegins[first])
        let active = Task { await h.engine.send(begin, to: id) }
        for await _ in gated.started.stream {}
        let chunk = Task { await h.engine.sendUploadChunk(second, index: 0, bytes: Data([4]), to: id) }
        let file = Task { await h.engine.requestWindow(raw, from: 0) }
        let manifest = Task { await h.engine.requestWindow(html, from: 0) }
        await eventually("both lanes queued") { await socket.pendingWrites == 3 }
        stream.output.finish()
        gated.gate.continuation.finish()
        await file.value
        await manifest.value
        let began = await active.value, sent = await chunk.value
        XCTAssertTrue(began && sent)
        await h.advance(until: { h.mac.count(Resync.type) == 6 }, limit: 5)
        let begins = try h.mac.received(UploadBegin.type).map { try $0.body(as: UploadBegin.self).uploadId }
        XCTAssertEqual(begins, [first])
        XCTAssertEqual(h.mac.count(UploadChunk.type), 1)
        XCTAssertEqual(h.mac.count(AssetGet.type), 1)
        XCTAssertEqual(h.mac.count(HtmlGet.type), 1)
    }

    func testDelayedHydrationSwitchesToDirectBeforeAndAfterBucketSleep() async throws {
        let h = Harness()
        h.mac.caps.localTransfer = true
        await h.pair()
        let id = h.mac.macId
        await eventually("rendezvous") { h.mac.count(DirectRequest.type) == 1 }
        let attempt = try unwrap(await h.engine.directAttempts[id])
        await h.engine.exhaustBrokerBudget()
        let ids = await h.engine.reserveHydration(id, epoch: h.mac.epoch)
        await eventually("delayed hydration") { h.clock.sleeperCount >= 32 }
        await h.advance(until: { h.mac.count(RequestGet.type) == 1 }, step: 0.1, limit: 2)
        let first = try XCTUnwrap(h.mac.received(RequestGet.type).first).body(as: RequestGet.self)
        let extra = RequestGet(requestId: Bytes.newId())
        let reserved = try unwrap(await h.engine.prepareSend(extra, to: id))
        let (stream, peer) = MemoryStream.pair()
        let remote = DirectSocket(connection: peer, readTimeout: 2)
        defer { remote.close() }
        let sender = try Sender(h, remote)
        await h.engine.finishDirect(id, id: attempt.id, socket: DirectSocket(connection: stream))
        let immediate = Task { await h.engine.publishPrepared(reserved) }
        let promoted = try sender.openUp(await remote.receive()).body(as: RequestGet.self)
        XCTAssertEqual(promoted.requestId, extra.requestId)
        _ = await immediate.value
        await h.clock.advance(by: 34)
        var remaining = Set(ids)
        remaining.remove(first.requestId)
        for _ in 1..<32 {
            let request = try sender.openUp(await remote.receive()).body(as: RequestGet.self)
            XCTAssertNotNil(remaining.remove(request.requestId))
        }
        XCTAssertTrue(remaining.isEmpty)
        XCTAssertEqual(h.mac.count(RequestGet.type), 1)
    }

    func testPromotionRetiresEvenABrokerManifestStillWaitingForQuota() async throws {
        let h = Harness()
        h.mac.caps.localTransfer = true
        h.mac.caps.htmlBlocks = true
        await h.pair()
        let id = h.mac.macId
        await eventually("rendezvous") { h.mac.count(DirectRequest.type) == 1 }
        let attempt = try unwrap(await h.engine.directAttempts[id])
        let key = DownloadKey(assetId: Bytes.newId(), variant: .original)
        await h.engine.trackDownload(key, macId: id, html: true)
        await h.engine.exhaustBrokerBudget()
        let manifest = Task { await h.engine.requestWindow(key, from: 0) }
        await eventually("manifest reserved") { await h.engine.waitingForManifest(key) }
        let (stream, peer) = MemoryStream.pair()
        let remote = DirectSocket(connection: peer, readTimeout: 2)
        defer { remote.close() }
        let sender = try Sender(h, remote)
        await h.engine.finishDirect(id, id: attempt.id, socket: DirectSocket(connection: stream))
        let raw = try sender.openUp(await remote.receive()).body(as: AssetGet.self)
        XCTAssertEqual(raw.assetId, key.assetId)
        await h.clock.advance(by: 2)
        await manifest.value
        _ = await h.engine.send(RequestGet(requestId: Bytes.newId()), to: id)
        let next = try sender.openUp(await remote.receive())
        XCTAssertEqual(next.t, RequestGet.type)
        XCTAssertEqual(h.mac.count(HtmlGet.type), 0)
    }

    func testBrokerPreviewDuplicateIsFreeAndGapClosesPage() async throws {
        let h = Harness()
        h.mac.caps.localTransfer = true
        await h.engine.setAutoDirect(false)
        await h.pair()
        let id = h.mac.macId
        let page = try await h.engine.openLocalPreview(macId: id, broker: true)
        let pageID = try unwrap(await h.engine.pages[id]?.id)
        await h.engine.readyPage(id, id: pageID)
        func receive(_ seq: UInt64) async throws {
            let head = try Plain(blobHeader: PreviewData(id: pageID, seq: seq), nowMs: h.clock.nowMs())
            await h.engine.receivePage(id, head, Data([UInt8(seq)]), broker: true, length: 50)
        }
        try await receive(0)
        try await receive(0)
        try await receive(1)
        let state = try unwrap(await h.engine.pages[id])
        XCTAssertEqual(state.received, 2)
        XCTAssertEqual(state.bytes, 200)
        try await receive(3)
        await eventually("sequence gap ends forwarding") { h.mac.count(PreviewEnd.type) == 1 }
        var chunks: [Data] = []
        for await event in page.events {
            if case .data(let data) = event { chunks.append(data) }
        }
        XCTAssertEqual(chunks, [Data([0]), Data([1])])
        XCTAssertEqual(h.mac.count(PreviewEnd.type), 1)
    }
}
