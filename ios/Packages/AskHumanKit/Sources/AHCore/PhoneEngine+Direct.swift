import AHProtocol
import Foundation
import Network

typealias DirectDialResult = (socket: DirectSocket, target: DirectDialTarget)

enum DirectPriority: Sendable { case high, bulk }

enum DirectTransferKey: Hashable, Sendable {
    case upload(String)
    case download(DownloadKey)

    init?(_ plain: Plain) {
        switch plain.t {
        case UploadBegin.type, UploadChunk.type:
            guard let id = plain.b["uploadId"]?.stringValue else { return nil }
            self = .upload(id)
        case AssetGet.type, HtmlGet.type:
            guard let id = plain.b["assetId"]?.stringValue else { return nil }
            let preview = plain.t == AssetGet.type && plain.b["variant"]?.stringValue == AssetVariant.preview.rawValue
            self = .download(DownloadKey(assetId: id, variant: preview ? .preview : .original))
        default: return nil
        }
    }
}

protocol DirectStream: Sendable {
    func readSome(maxLength: Int) async throws -> Data
    func write(_ bytes: Data) async throws
    func cancel()
}

extension NWConnection: DirectStream {
    func readSome(maxLength: Int) async throws -> Data {
        try await withCheckedThrowingContinuation { continuation in
            receive(minimumIncompleteLength: 1, maximumLength: maxLength) { data, _, _, error in
                if error == nil, let data, !data.isEmpty { continuation.resume(returning: data) }
                else { continuation.resume(throwing: BackendError.macOffline) }
            }
        }
    }

    func write(_ bytes: Data) async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            send(content: bytes, completion: .contentProcessed { error in
                if let error { continuation.resume(throwing: error) }
                else { continuation.resume() }
            })
        }
    }
}

/// One authenticated stream. Only the writer owns the send queues and idle heartbeat.
actor DirectSocket {
    private let connection: any DirectStream
    private let keepaliveInterval: TimeInterval
    private let readTimeout: TimeInterval
    private struct Write {
        let frame: Data
        let id: DirectTransferKey?
        let done: CheckedContinuation<Void, Error>?
    }
    private var high: [Write] = []
    private var bulk: [Write] = []
    private var active: Write?
    private var idle: Task<Void, Never>?
    private var closed = false
    private(set) var interruptedWriteIDs: Set<DirectTransferKey> = []

    init(connection: any DirectStream, keepaliveInterval: TimeInterval = 10, readTimeout: TimeInterval = 25) {
        self.connection = connection
        self.keepaliveInterval = keepaliveInterval
        self.readTimeout = readTimeout
    }

    var pendingWrites: Int { high.count + bulk.count }

    func send(_ frame: Data, priority: DirectPriority, id: DirectTransferKey? = nil) async throws {
        guard !closed else { throw BackendError.macOffline }
        try await withCheckedThrowingContinuation { done in
            let item = Write(frame: frame, id: id, done: done)
            switch priority {
            case .high: high.append(item)
            case .bulk: bulk.append(item)
            }
            pump()
        }
    }

    private func pump(heartbeat: Bool = false) {
        guard !closed, active == nil else { return }
        idle?.cancel()
        let item: Write
        if !high.isEmpty { item = high.removeFirst() }
        else if !bulk.isEmpty { item = bulk.removeFirst() }
        else if heartbeat { item = Write(frame: Data(), id: nil, done: nil) }
        else {
            idle = Task { [weak self, keepaliveInterval] in
                try? await Task.sleep(for: .seconds(keepaliveInterval))
                if !Task.isCancelled { await self?.pump(heartbeat: true) }
            }
            return
        }
        active = item
        var size = UInt32(item.frame.count).bigEndian
        let bytes = withUnsafeBytes(of: &size) { Data($0) } + item.frame
        Task {
            do {
                try await write(bytes)
                active?.done?.resume()
                active = nil
                pump()
            } catch { stop() }
        }
    }

    nonisolated func close() {
        connection.cancel()
        Task { await stop() }
    }

    func stop() {
        guard !closed else { return }
        closed = true
        // Cancellation can wake the reader before the interrupted sender handles its error.
        if let id = active?.id { interruptedWriteIDs.insert(id) }
        interruptedWriteIDs.formUnion(high.compactMap(\.id))
        interruptedWriteIDs.formUnion(bulk.compactMap(\.id))
        connection.cancel()
        idle?.cancel()
        active?.done?.resume(throwing: BackendError.macOffline)
        active = nil
        for item in high + bulk { item.done?.resume(throwing: BackendError.macOffline) }
        high.removeAll()
        bulk.removeAll()
    }

    // Cancellation unblocks Network.framework. Only its callback resumes the continuation.
    private nonisolated func watchdog() -> Task<Void, Error> {
        Task {
            try await Task.sleep(for: .seconds(readTimeout))
            await stop()
        }
    }

    private nonisolated func write(_ bytes: Data) async throws {
        let timeout = watchdog()
        defer { timeout.cancel() }
        try await connection.write(bytes)
    }

    private nonisolated func readExact(_ count: Int) async throws -> Data {
        var bytes = Data()
        bytes.reserveCapacity(count)
        while bytes.count < count {
            let timeout = watchdog()
            defer { timeout.cancel() }
            bytes.append(try await connection.readSome(maxLength: min(count - bytes.count, 65_536)))
        }
        return bytes
    }

    nonisolated func receive() async throws -> Data {
        while true {
            let count = try await readExact(4).reduce(0) { ($0 << 8) | Int($1) }
            if count == 0 { continue }
            guard count <= Wire.maxEnvelopeBytes else { throw BackendError.macOffline }
            return try await readExact(count)
        }
    }

    static func isAllowedDirectHost(_ host: String, allowLoopback: Bool = false) -> Bool {
        if let ip = IPv4Address(host) {
            let bytes = ip.rawValue
            switch (bytes[0], bytes[1]) {
            case (10, _), (172, 16...31), (192, 168), (169, 254), (100, 64...127): return true
            case (127, _): return allowLoopback
            default: return false
            }
        }
        guard let ip = IPv6Address(host) else { return false }
        return ip.rawValue[0] & 0xfe == 0xfc || (allowLoopback && ip == .loopback)
    }

    private static func firstReady(_ group: inout TaskGroup<DirectDialResult?>) async -> DirectDialResult? {
        while let candidate = await group.next() {
            guard let winner = candidate else { continue }
            group.cancelAll()
            while let other = await group.next() { other?.socket.close() }
            await winner.socket.pump()
            return winner
        }
        return nil
    }

    static func connectDirectMode(
        endpoints: [DirectDialTarget], allowLoopback: Bool = false,
        keepaliveInterval: TimeInterval = 10, readTimeout: TimeInterval = 25
    ) async -> DirectDialResult? {
        await withTaskGroup(of: DirectDialResult?.self) { group in
            for target in endpoints {
                guard let endpoint = target.endpoint(allowLoopback: allowLoopback) else { continue }
                group.addTask {
                    let tcp = NWProtocolTCP.Options()
                    tcp.noDelay = true
                    let connection = NWConnection(to: endpoint, using: NWParameters(tls: nil, tcp: tcp))
                    let (states, output) = AsyncStream<NWConnection.State>.makeStream()
                    connection.stateUpdateHandler = { output.yield($0) }
                    connection.start(queue: .global())
                    let timeout = Task {
                        try await Task.sleep(for: .seconds(readTimeout))
                        output.finish()
                    }
                    defer {
                        timeout.cancel()
                        connection.stateUpdateHandler = nil
                    }
                    for await state in states {
                        switch state {
                        case .ready:
                            return (DirectSocket(connection: connection, keepaliveInterval: keepaliveInterval, readTimeout: readTimeout), target)
                        case .failed, .cancelled: output.finish()
                        default: continue
                        }
                    }
                    connection.cancel()
                    return nil
                }
            }
            return await firstReady(&group)
        }
    }

    static func connect(
        _ offer: DirectOffer, allowLoopback: Bool = false,
        keepaliveInterval: TimeInterval = 10, readTimeout: TimeInterval = 25
    ) async -> DirectSocket? {
        guard let key = Bytes.b64uDecode(offer.secret), key.count == 32,
              let port = NWEndpoint.Port(rawValue: offer.port), offer.port != 0 else { return nil }
        let nonce = Data(repeating: 0, count: 12)
        let aad = Data(offer.id.utf8)
        guard let proof = try? AHCrypto.seal(key: key, nonce: nonce, aad: aad, plaintext: Data()) else { return nil }
        let result = await withTaskGroup(of: DirectDialResult?.self) { group in
            for host in offer.hosts where isAllowedDirectHost(host, allowLoopback: allowLoopback) {
                group.addTask {
                    let tcp = NWProtocolTCP.Options()
                    tcp.noDelay = true
                    let connection = NWConnection(host: NWEndpoint.Host(host), port: port, using: NWParameters(tls: nil, tcp: tcp))
                    let socket = DirectSocket(connection: connection, keepaliveInterval: keepaliveInterval, readTimeout: readTimeout)
                    return await withTaskCancellationHandler {
                        connection.start(queue: .global())
                        do {
                            try await socket.write(proof)
                            let tag = try await socket.readExact(16)
                            if AHCrypto.open(key: key, nonce: Data(repeating: 1, count: 12), aad: aad, ciphertext: tag) != nil {
                                return (socket, .host(host, offer.port))
                            }
                        } catch {}
                        connection.cancel()
                        return nil
                    } onCancel: { connection.cancel() }
                }
            }
            return await firstReady(&group)
        }
        return result?.socket
    }
}

struct DirectAttempt {
    let id = Bytes.newId()
    var waiters: [CheckedContinuation<Bool, Never>] = []
    var task: Task<Void, Never>?
}

extension PhoneEngine {
    func maybeAutoConnectDirect(_ macId: String) {
        guard !isDirectMac(macId), autoDirect, foreground, let mac = macs[macId], mac.sync == .synced, mac.caps?.localTransfer == true,
              mac.takesBinary, directSockets[macId] == nil, directAttempts[macId] == nil,
              !unreachable.contains(macId) else { return }
        Task { [weak self] in await self?.ensureDirect(macId) }
    }

    /// Share a single attempt across concurrent transfers. A failed path is tried again on
    /// a network change, a new session, or when the person explicitly opens a local page.
    @discardableResult
    func ensureDirect(_ macId: String, explicit: Bool = false) async -> Bool {
        if isDirectMac(macId) {
            if explicit { wakeDirect(macId) }
            await directConnectTasks[macId]?.value
            return directSockets[macId] != nil
        }
        guard let mac = macs[macId], mac.caps?.localTransfer == true, mac.takesBinary, mac.sync == .synced else { return false }
        if directSockets[macId] != nil { return true }
        if !explicit && (!autoDirect || unreachable.contains(macId)) { return false }
        return await withCheckedContinuation { continuation in
            if directAttempts[macId] != nil {
                directAttempts[macId]?.waiters.append(continuation)
                return
            }
            let attempt = DirectAttempt(waiters: [continuation])
            directAttempts[macId] = attempt
            Task {
                guard directAttempts[macId]?.id == attempt.id else { return }
                guard await send(DirectRequest(id: attempt.id), to: macId) else {
                    finishDirect(macId, id: attempt.id, socket: nil)
                    return
                }
                guard directAttempts[macId]?.id == attempt.id else { return }
                after("direct." + macId, 3) { engine in
                    await engine.finishDirect(macId, id: attempt.id, socket: nil)
                }
            }
        }
    }

    func acceptOffer(_ macId: String, offer: DirectOffer) {
        guard let attempt = directAttempts[macId], attempt.id == offer.id, attempt.task == nil else { return }
        directAttempts[macId]?.task = Task {
            let socket = await DirectSocket.connect(offer)
            finishDirect(macId, id: offer.id, socket: socket)
        }
    }

    func finishDirect(_ macId: String, id: String, socket: DirectSocket?) {
        guard directAttempts[macId]?.id == id, let attempt = directAttempts.removeValue(forKey: macId) else {
            socket?.close()
            return
        }
        cancelTimer("direct." + macId)
        if let socket {
            unreachable.remove(macId)
            directSockets[macId] = socket
            directLinkIds[macId] = id
            let promoted = downloads.compactMap { key, download in
                download.macId == macId && download.html != nil ? key : nil
            }
            for key in promoted { retireHTML(key) }
            publish()
            Task { await readDirect(macId, socket: socket) }
            for key in promoted {
                Task { [weak self] in await self?.requestWindow(key, from: 0) }
            }
        } else {
            attempt.task?.cancel()
            unreachable.insert(macId)
        }
        for waiter in attempt.waiters { waiter.resume(returning: socket != nil) }
    }

    func readDirect(_ macId: String, socket: DirectSocket) async {
        frames: while let frame = try? await socket.receive(), directSockets[macId] === socket, let user = topicUser(for: macId) {
            let topic = Wire.topicDown(user: user, phoneId: vault.phoneId())
            switch openFromMac(topic: topic, payload: frame, expected: macId) {
            case .duplicate: continue
            case .invalid: break frames
            case .ok(_, let plain, let blob):
                if plain.t == PreviewData.type {
                    receivePage(macId, plain, blob, broker: false, length: 0)
                } else {
                    let publication = await dispatch(macId: macId, plain: plain, blob: blob)
                    finishEventPublication(publication)
                }
            }
        }
        onUnexpectedDirectLoss(macId, socket: socket)
    }

    func onUnexpectedDirectLoss(_ macId: String, socket: DirectSocket, transferKey: DirectTransferKey? = nil) {
        guard directSockets[macId] === socket else { return }
        if isDirectMac(macId) {
            let remaining = remainingTargets.removeValue(forKey: macId)
            resetPeer(macId, preserveTransfers: exportingMacIds.contains(macId))
            if let remaining, !remaining.isEmpty {
                connectPeer(macId, remaining: remaining)
            } else {
                scheduleDirectRetry(macId)
            }
            return
        }
        let failedId = directLinkIds[macId]
        dropDirect(macId)
        unreachable.insert(macId)
        guard let mac = macs[macId], mac.sync == .synced else { return }
        let sessionSeq = mac.sessionSeq
        macs[macId]?.fetching.removeAll()
        macs[macId]?.ackSent.removeAll()
        macs[macId]?.seenSent.removeAll()
        // Sends started during the close barrier already own their broker delivery.
        let candidateUploads = Set(uploadBegins.keys.filter { uploadOwners[$0] == macId })
        let candidateDownloads = Set(downloads.keys.filter { downloads[$0]?.macId == macId })
        let replayOutboxIds = outbox.values
            .filter { $0.macId == macId && !transmittingOutboxIds.contains($0.clientMsgId) }
            .sorted { $0.createdAt < $1.createdAt }
            .map(\.clientMsgId)
        if let failedId {
            pendingDirectClose[macId] = Task {
                defer { if !Task.isCancelled { pendingDirectClose[macId] = nil } }
                guard !Task.isCancelled, liveSession(macId, sessionSeq),
                      let close = prepareSend(DirectRequest(id: failedId, close: true), to: macId) else { return }
                // Publish directly so the close never waits on its own barrier.
                _ = await publishPayload(topic: close.topic, payload: close.bytes, retain: false)
            }
        }
        Task { [weak self] in
            await self?.recoverAfterDirectDrop(
                macId, sessionSeq: sessionSeq, socket: socket, transferKey: transferKey,
                candidateUploads: candidateUploads, candidateDownloads: candidateDownloads, replayOutboxIds: replayOutboxIds
            )
        }
    }

    private func recoverAfterDirectDrop(
        _ macId: String, sessionSeq: UInt64, socket: DirectSocket, transferKey: DirectTransferKey?,
        candidateUploads: Set<String>, candidateDownloads: Set<DownloadKey>, replayOutboxIds: [String]
    ) async {
        await socket.stop()
        var interrupted = await socket.interruptedWriteIDs
        if let transferKey { interrupted.insert(transferKey) }
        var uploads = Set<String>()
        var downloads = Set<DownloadKey>()
        for key in interrupted {
            switch key {
            case .upload(let id): uploads.insert(id)
            case .download(let key): downloads.insert(key)
            }
        }
        await pendingDirectClose[macId]?.value
        guard liveSession(macId, sessionSeq) else { return }
        // Replay independently of snapshot delivery. Keep the old timeout until transmit replaces it.
        for id in replayOutboxIds {
            guard liveSession(macId, sessionSeq) else { return }
            guard let live = outbox[id], !transmittingOutboxIds.contains(id) else { continue }
            await transmit(live)
        }
        guard liveSession(macId, sessionSeq) else { return }
        await resumeTransfers(
            macId, onlyUploads: candidateUploads, onlyDownloads: candidateDownloads,
            excludingUploads: uploads, excludingDownloads: downloads
        )
        for stream in ["inbox", "agents", "slot", "away", "marks", "follow"] {
            guard liveSession(macId, sessionSeq) else { return }
            await requestResync(macId, stream: stream)
        }
    }

    enum DirectSendResult { case sent, fallback, aborted }

    func liveSession(_ macId: String, _ sessionSeq: UInt64) -> Bool {
        guard isTransportReady(for: macId) else { return false }
        return macs[macId]?.sessionSeq == sessionSeq
    }

    func sendDirectOrDrop(
        _ macId: String, frame: Data, priority: DirectPriority, sessionSeq: UInt64, transferKey: DirectTransferKey? = nil
    ) async -> DirectSendResult {
        guard liveSession(macId, sessionSeq) else { return .aborted }
        guard let socket = directSockets[macId] else { return .fallback }
        do {
            try await socket.send(frame, priority: priority, id: transferKey)
            return .sent
        } catch {
            onUnexpectedDirectLoss(macId, socket: socket, transferKey: transferKey)
            return !isDirectMac(macId) && liveSession(macId, sessionSeq) ? .fallback : .aborted
        }
    }

    func dropDirect(_ macId: String) {
        if let attempt = directAttempts[macId] { finishDirect(macId, id: attempt.id, socket: nil) }
        unreachable.remove(macId)
        directLinkIds[macId] = nil
        if let socket = directSockets.removeValue(forKey: macId) {
            socket.close()
            publish()
        }
        if pages[macId]?.broker == false { finishPage(macId) }
    }

    func closeLinks(_ macId: String) {
        pendingDirectClose.removeValue(forKey: macId)?.cancel()
        dropDirect(macId)
        finishPage(macId)
    }
}
