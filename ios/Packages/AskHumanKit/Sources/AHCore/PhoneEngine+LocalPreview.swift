import AHProtocol
import Foundation

public enum LocalPreviewError: Error {
    case noDirectPath
    case unsupported
}

public struct LocalPreviewChannel: Sendable {
    public enum Event: Sendable {
        case ready
        case data(Data)
        case usage(Int)
    }
    public let events: AsyncStream<Event>
    public let send: @Sendable (Data) async -> Bool
    public let close: @Sendable () async -> Void
}

struct PageSession {
    let id: String
    let broker: Bool
    let output: AsyncStream<LocalPreviewChannel.Event>.Continuation
    var ready = false
    var received: UInt64 = 0
    var sent: UInt64 = 0
    var bytes: Int = 0
}

extension PhoneEngine {
    public func openLocalPreview(macId: String, broker: Bool) async throws -> LocalPreviewChannel {
        if isDirectMac(macId) {
            if broker { throw LocalPreviewError.unsupported }
            wakeDirect(macId)
        }
        guard let mac = macs[macId], mac.sync == .synced else { throw BackendError.macOffline }
        guard mac.caps?.localTransfer == true, mac.takesBinary else { throw LocalPreviewError.unsupported }
        if !broker {
            guard await ensureDirect(macId, explicit: true) else { throw LocalPreviewError.noDirectPath }
        }
        try Task.checkCancellation()
        finishPage(macId)
        let id = Bytes.newId()
        let (events, out) = AsyncStream<LocalPreviewChannel.Event>.makeStream(bufferingPolicy: .bufferingOldest(64))
        pages[macId] = PageSession(id: id, broker: broker, output: out)
        after("page." + macId, 10) { engine in await engine.stopPage(macId, id: id) }
        guard await send(PreviewStart(id: id, broker: broker), to: macId) else {
            finishPage(macId, id: id)
            throw BackendError.macOffline
        }
        return LocalPreviewChannel(events: events, send: { [weak self] data in
            await self?.sendPage(macId, id: id, data: data) ?? false
        }, close: { [weak self] in await self?.stopPage(macId, id: id) })
    }

    func readyPage(_ macId: String, id: String) {
        guard let page = pages[macId], page.id == id, !page.ready else { return }
        cancelTimer("page." + macId)
        pages[macId]?.ready = true
        page.output.yield(.ready)
    }

    func finishPage(_ macId: String, id: String? = nil) {
        guard let page = pages[macId], id == nil || page.id == id else { return }
        cancelTimer("page." + macId)
        pages[macId] = nil
        page.output.finish()
    }

    func stopPage(_ macId: String, id: String) async {
        guard pages[macId]?.id == id else { return }
        finishPage(macId, id: id)
        await send(PreviewEnd(id: id), to: macId)
    }

    private func pageUsage(_ macId: String, id: String, count: Int) {
        guard var page = pages[macId], page.id == id, page.broker else { return }
        // The sender publishes once and the broker delivers once. This is an estimate
        // of the billable traffic, not a second entry in the monthly ledger.
        page.bytes += count * 2
        pages[macId] = page
        page.output.yield(.usage(page.bytes))
    }

    func receivePage(_ macId: String, _ head: Plain, _ data: Data?, broker: Bool, length: Int) {
        guard let page = pages[macId], let batch = try? head.body(as: PreviewData.self),
              page.id == batch.id else { return }
        guard page.broker == broker, page.ready, let data else {
            Task { await stopPage(macId, id: page.id) }
            return
        }
        if batch.seq < page.received { return }
        guard batch.seq == page.received, case .enqueued = page.output.yield(.data(data)) else {
            Task { await stopPage(macId, id: page.id) }
            return
        }
        pages[macId]?.received += 1
        pageUsage(macId, id: page.id, count: length)
    }

    private func sendPage(_ macId: String, id: String, data: Data) async -> Bool {
        guard let page = pages[macId], page.id == id, page.ready, let mac = macs[macId],
              let user = topicUser(for: macId), isTransportReady(for: macId),
              let head = try? Plain(blobHeader: PreviewData(id: id, seq: page.sent), nowMs: clock.nowMs()) else { return false }
        let topic = Wire.topicUp(user: user, macId: macId)
        guard let frame = AHEnvelope.sealBlob(key: mac.record.p2m, scope: .topic(topic),
            sender: mac.record.phoneId, kid: mac.record.kid, head: head, bytes: data) else { return false }
        pages[macId]?.sent += 1
        if !page.broker {
            return await sendDirectOrDrop(macId, frame: frame, priority: .bulk, sessionSeq: mac.sessionSeq) == .sent
        }
        let wait = bucket.take(now: clock.now().timeIntervalSince1970)
        if wait > 0 { try? await clock.sleep(seconds: wait) }
        guard pages[macId]?.id == id, liveSession(macId, mac.sessionSeq),
              await publishPayload(topic: topic, payload: frame, retain: false) else { return false }
        pageUsage(macId, id: id, count: frame.count)
        return true
    }
}
