import AHProtocol
import Foundation
import Network

/// A private HTTP CONNECT endpoint for one ephemeral WebKit data store. Only the
/// CONNECT header is interpreted here. The development server speaks to WebKit.
@MainActor
public final class LocalWebProxy {
    public let password = Bytes.newId()
    private let channel: LocalPreviewChannel
    private let authorize: (UInt16) async -> Bool
    private let listener: NWListener
    private var next: UInt32 = 1
    private var streams: [UInt32: NWConnection] = [:]
    private var pending: [(Data, CheckedContinuation<Bool, Never>)] = []
    private var sending = false
    private var stopped = false

    public init(channel: LocalPreviewChannel, authorize: @escaping (UInt16) async -> Bool) throws {
        self.channel = channel
        self.authorize = authorize
        let params = NWParameters.tcp
        params.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: .any)
        listener = try NWListener(using: params)
    }

    public func start(ready: @escaping @MainActor (UInt16) -> Void) {
        listener.stateUpdateHandler = { [weak self] state in
            Task { @MainActor [weak self] in
                guard let self, !stopped else { return }
                switch state {
                case .ready:
                    if let port = listener.port { ready(port.rawValue) }
                case .failed: stop()
                default: break
                }
            }
        }
        listener.newConnectionHandler = { [weak self] connection in
            Task { @MainActor [weak self] in
                guard let self, !stopped, streams.count < 64 else { connection.cancel(); return }
                let id = next
                next += 1
                streams[id] = connection
                connection.start(queue: .global())
                await serve(connection, id: id)
            }
        }
        listener.start(queue: .main)
    }

    public func stop() {
        guard !stopped else { return }
        stopped = true
        listener.cancel()
        for connection in streams.values { connection.cancel() }
        streams.removeAll()
        Task { [channel] in await channel.close() }
    }

    public func receive(_ batch: Data) async throws {
        for part in try PreviewRecord.decode(batch) {
            guard part.port == 0 else { throw URLError(.badServerResponse) }
            guard let connection = streams[part.stream] else { continue }
            if part.data.isEmpty {
                connection.cancel()
            } else if !(await write(connection, part.data)) {
                connection.cancel()
            }
        }
    }

    private func serve(_ connection: NWConnection, id: UInt32) async {
        defer { streams[id] = nil; connection.cancel() }
        var request = Data()
        let delimiter = Data("\r\n\r\n".utf8)
        while request.range(of: delimiter) == nil {
            guard request.count < 16384, let more = await read(connection) else { return }
            request.append(more)
        }
        guard let boundary = request.range(of: delimiter),
              let header = String(data: request[..<boundary.lowerBound], encoding: .utf8) else { return }
        let lines = header.components(separatedBy: "\r\n")
        let auth = "Basic " + Data("AskHuman:\(password)".utf8).base64EncodedString()
        guard lines.dropFirst().contains(where: { line in
            let field = line.split(separator: ":", maxSplits: 1)
            return field.count == 2 && field[0].lowercased() == "proxy-authorization"
                && field[1].trimmingCharacters(in: .whitespaces) == auth
        }) else {
            let challenge = "407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"AskHuman\""
            await refuse(connection, challenge)
            return
        }
        let fields = lines[0].split(separator: " ")
        let expectedPrefix = LocalPreviewTarget.proxyHost + ":"
        guard fields.count == 3, fields[0] == "CONNECT",
              fields[1].lowercased().hasPrefix(expectedPrefix),
              let port = UInt16(fields[1].dropFirst(expectedPrefix.count)), port > 0,
              await authorize(port), !stopped else {
            await refuse(connection, "403 Forbidden")
            return
        }
        guard await write(connection, Data("HTTP/1.1 200 Connection Established\r\n\r\n".utf8)) else { return }
        guard await enqueue(PreviewRecord(stream: id, port: port, data: Data(request[boundary.upperBound...]))) else { return }
        while let bytes = await read(connection) {
            guard await enqueue(PreviewRecord(stream: id, port: 0, data: bytes)) else { return }
        }
        _ = await enqueue(PreviewRecord(stream: id, port: 0, data: Data()))
    }

    private func refuse(_ connection: NWConnection, _ status: String) async {
        _ = await write(connection, Data("HTTP/1.1 \(status)\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".utf8))
    }

    private func read(_ connection: NWConnection) async -> Data? {
        await withCheckedContinuation { continuation in
            connection.receive(minimumIncompleteLength: 1, maximumLength: 32768) { data, _, _, _ in
                continuation.resume(returning: data?.isEmpty == false ? data : nil)
            }
        }
    }

    private func write(_ connection: NWConnection, _ data: Data) async -> Bool {
        await withCheckedContinuation { continuation in
            connection.send(content: data, completion: .contentProcessed { continuation.resume(returning: $0 == nil) })
        }
    }

    // Each stream waits for its write before reading again. Coalesce the records
    // waiting on a busy channel without adding a timer to interactive traffic.
    private func enqueue(_ record: PreviewRecord) async -> Bool {
        guard !stopped else { return false }
        return await withCheckedContinuation { continuation in
            pending.append((record.encoded, continuation))
            if !sending {
                sending = true
                Task { await drain() }
            }
        }
    }

    private func drain() async {
        while !pending.isEmpty {
            var batch = Data()
            var writers: [CheckedContinuation<Bool, Never>] = []
            while let first = pending.first, batch.count + first.0.count <= Wire.assetChunkBytes {
                batch.append(first.0)
                writers.append(first.1)
                pending.removeFirst()
            }
            let ok = stopped ? false : await channel.send(batch)
            for writer in writers { writer.resume(returning: ok) }
            if !ok { stop() }
        }
        sending = false
    }
}
