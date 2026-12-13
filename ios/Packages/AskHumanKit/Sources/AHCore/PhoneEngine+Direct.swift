import AHProtocol
import Foundation
import Network

/// The encrypted MQTT rendezvous names a one-use listener. The proofs use separate
/// nonces under a fresh secret. Subsequent packets keep their normal authenticated envelopes.
final class DirectSocket: Sendable {
    let connection: NWConnection

    init(host: String, port: NWEndpoint.Port) {
        let tcp = NWProtocolTCP.Options()
        tcp.noDelay = true
        connection = NWConnection(host: NWEndpoint.Host(host), port: port, using: NWParameters(tls: nil, tcp: tcp))
    }

    private func read(_ count: Int) async throws -> Data {
        try await withCheckedThrowingContinuation { continuation in
            connection.receive(minimumIncompleteLength: count, maximumLength: count) { data, _, _, _ in
                if let data, data.count == count { continuation.resume(returning: data) }
                else { continuation.resume(throwing: BackendError.macOffline) }
            }
        }
    }

    private func write(_ bytes: Data) async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            connection.send(content: bytes, completion: .contentProcessed { error in
                if let error { continuation.resume(throwing: error) }
                else { continuation.resume() }
            })
        }
    }

    func send(_ frame: Data) async throws {
        var size = UInt32(frame.count).bigEndian
        try await write(withUnsafeBytes(of: &size) { Data($0) } + frame)
    }

    func receive() async throws -> Data {
        let count = try await read(4).reduce(0) { ($0 << 8) | Int($1) }
        guard count > 0, count <= Wire.maxEnvelopeBytes else { throw BackendError.macOffline }
        return try await read(count)
    }

    static func connect(_ offer: DirectOffer) async -> DirectSocket? {
        guard let key = Bytes.b64uDecode(offer.secret), key.count == 32,
              let port = NWEndpoint.Port(rawValue: offer.port), offer.port != 0 else { return nil }
        let nonce = Data(repeating: 0, count: 12)
        let aad = Data(offer.id.utf8)
        guard let proof = try? AHCrypto.seal(key: key, nonce: nonce, aad: aad, plaintext: Data()) else { return nil }
        return await withTaskGroup(of: DirectSocket?.self) { group in
            for host in offer.hosts where IPv4Address(host) != nil {
                group.addTask {
                    let socket = DirectSocket(host: host, port: port)
                    return await withTaskCancellationHandler {
                        socket.connection.start(queue: .global())
                        do {
                            try await socket.write(proof)
                            let tag = try await socket.read(16)
                            if AHCrypto.open(key: key, nonce: Data(repeating: 1, count: 12), aad: aad, ciphertext: tag) != nil {
                                return socket
                            }
                        } catch {}
                        socket.connection.cancel()
                        return nil
                    } onCancel: { socket.connection.cancel() }
                }
            }
            for await result in group {
                if let result { group.cancelAll(); return result }
            }
            return nil
        }
    }
}

struct DirectAttempt {
    let id = Bytes.newId()
    var waiters: [CheckedContinuation<Bool, Never>] = []
    var task: Task<Void, Never>?
}

extension PhoneEngine {
    /// Share a single attempt across concurrent downloads. A failed path is tried again on
    /// a network change, a new session, or when the person explicitly opens a local page.
    @discardableResult
    func ensureDirect(_ macId: String, explicit: Bool = false) async -> Bool {
        guard let mac = macs[macId], mac.caps?.localTransfer == true, mac.takesBinary, mac.sync == .synced else { return false }
        if directSockets[macId] != nil { return true }
        if !explicit && unreachable.contains(macId) { return false }
        return await withCheckedContinuation { continuation in
            if directAttempts[macId] != nil {
                directAttempts[macId]?.waiters.append(continuation)
                return
            }
            let attempt = DirectAttempt(waiters: [continuation])
            directAttempts[macId] = attempt
            after("direct." + macId, 3) { engine in
                await engine.finishDirect(macId, id: attempt.id, socket: nil)
            }
            Task {
                if !(await send(DirectRequest(id: attempt.id), to: macId)) {
                    finishDirect(macId, id: attempt.id, socket: nil)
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
            socket?.connection.cancel()
            return
        }
        cancelTimer("direct." + macId)
        if let socket {
            unreachable.remove(macId)
            directSockets[macId] = socket
            Task { await readDirect(macId, socket: socket) }
        } else {
            attempt.task?.cancel()
            unreachable.insert(macId)
        }
        for waiter in attempt.waiters { waiter.resume(returning: socket != nil) }
    }

    func readDirect(_ macId: String, socket: DirectSocket) async {
        while let frame = try? await socket.receive(), directSockets[macId] === socket, let active = activeSettings {
            let topic = Wire.topicDown(user: active.username, phoneId: vault.phoneId())
            guard let opened = openFromMac(topic: topic, payload: frame), opened.macId == macId,
                  opened.blob != nil else { break }
            if opened.plain.t == PreviewData.type {
                receivePage(macId, opened.plain, opened.blob, broker: false, length: 0)
            } else {
                await dispatch(macId: macId, plain: opened.plain, blob: opened.blob)
            }
        }
        guard directSockets[macId] === socket else { return }
        dropDirect(macId)
        unreachable.insert(macId)
        if macs[macId]?.sync == .synced { await resumeTransfers(macId) }
    }

    func dropDirect(_ macId: String) {
        if let attempt = directAttempts[macId] { finishDirect(macId, id: attempt.id, socket: nil) }
        unreachable.remove(macId)
        directSockets.removeValue(forKey: macId)?.connection.cancel()
        if pages[macId]?.broker == false { finishPage(macId) }
    }

    func closeLinks(_ macId: String) {
        dropDirect(macId)
        finishPage(macId)
    }
}
