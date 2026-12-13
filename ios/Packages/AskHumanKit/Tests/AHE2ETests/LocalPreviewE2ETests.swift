import XCTest
import Network
@testable import AHCore
import AHProtocol

/// A disposable development server. Each request gets the same response and a clean EOF.
final class PreviewSite {
    let listener: NWListener
    var port: UInt16 { listener.port!.rawValue }
    let response: Data

    init(body: Data) async throws {
        let params = NWParameters.tcp
        params.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: .any)
        listener = try NWListener(using: params)
        response = Data("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: \(body.count)\r\nConnection: close\r\n\r\n".utf8) + body
        listener.newConnectionHandler = { [response] conn in
            conn.start(queue: .global())
            conn.receive(minimumIncompleteLength: 1, maximumLength: 16384) { data, _, _, _ in
                guard data != nil else { conn.cancel(); return }
                conn.send(content: response, isComplete: true, completion: .contentProcessed { _ in conn.cancel() })
            }
        }
        try await withCheckedThrowingContinuation { (ready: CheckedContinuation<Void, Error>) in
            listener.stateUpdateHandler = { state in
                switch state {
                case .ready: ready.resume()
                case .failed(let error): ready.resume(throwing: error)
                default: break
                }
            }
            listener.start(queue: .main)
        }
        listener.stateUpdateHandler = nil
    }

    deinit { listener.cancel() }
}

final class LocalPreviewE2ETests: E2ECase {
    func testDirectAndExplicitBrokerPageCarryTheSameResponse() async throws {
        try XCTSkipIf(environment.usesRealServices, "local traffic fixture")
        try await pair()
        let id = try unwrap(await phone.state().macs.first?.id)
        let site = try await PreviewSite(body: Data(repeating: 42, count: 1_050_001))
        for broker in [false, true] {
            let page = try await phone.engine.openLocalPreview(macId: id, broker: broker)
            let deadline = Task {
                try await Task.sleep(for: .seconds(15))
                await page.close()
            }
            defer { deadline.cancel() }
            var response = Data()
            var usage = 0
            var closed = false
            for await event in page.events {
                switch event {
                case .ready:
                    let get = Data("GET /path?test=1 HTTP/1.1\r\nHost: localhost:\(site.port)\r\n\r\n".utf8)
                    let sent = await page.send(PreviewRecord(stream: 1, port: site.port, data: get).encoded)
                    XCTAssertTrue(sent)
                case .data(let bytes):
                    for record in try PreviewRecord.decode(bytes) {
                        XCTAssertEqual(record.stream, 1)
                        XCTAssertEqual(record.port, 0)
                        if record.data.isEmpty { closed = true }
                        response.append(record.data)
                    }
                case .usage(let bytes):
                    XCTAssertGreaterThan(bytes, usage)
                    usage = bytes
                }
                if closed && (!broker || usage >= response.count * 2) { break }
            }
            XCTAssertTrue(closed)
            XCTAssertEqual(response, site.response)
            if broker { XCTAssertGreaterThan(usage, 2 * site.response.count) }
            else { XCTAssertEqual(usage, 0) }
            await page.close()
            let sentAfterClose = await page.send(Data([1]))
            XCTAssertFalse(sentAfterClose)
        }
    }
}
