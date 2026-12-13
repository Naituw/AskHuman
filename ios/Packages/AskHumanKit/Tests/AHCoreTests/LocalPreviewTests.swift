import XCTest
import Network
import AHProtocol
@testable import AHCore

final class LocalPreviewTests: XCTestCase {
    func testOnlyExplicitLoopbackTargetsAndPreservesURLBytes() throws {
        for host in ["127.0.0.1", "[::1]", "localhost", "LOCALHOST"] {
            let raw = "http://\(host):4173/a%20b/%2F?x=1+2%26&y=%23#section"
            let target = try XCTUnwrap(LocalPreviewTarget(try XCTUnwrap(URL(string: raw))))
            XCTAssertEqual(target.port, 4173)
            XCTAssertEqual(target.url.absoluteString, raw.replacingOccurrences(of: host, with: "localhost"))
        }
        XCTAssertEqual(LocalPreviewTarget(URL(string: "https://localhost/")!)?.port, 443)
        XCTAssertEqual(LocalPreviewTarget(URL(string: "http://localhost/")!)?.port, 80)
        for raw in ["ws://localhost", "http://localhost.example", "https://localhost@remote.test",
                    "http://u:p@localhost", "http://localhost:0", "http://localhost:65536", "http://192.168.0.1"] {
            XCTAssertNil(LocalPreviewTarget(try XCTUnwrap(URL(string: raw))), raw)
        }
    }

    func testPreviewRecordsUseNetworkByteOrderAndRejectTruncation() throws {
        let one = PreviewRecord(stream: 0x12345678, port: 0x9abc, data: Data([0, 255])).encoded
        XCTAssertEqual(one, Data([0x12,0x34,0x56,0x78,0x9a,0xbc,0,0,0,2,0,255]))
        let close = PreviewRecord(stream: 1, port: 0, data: Data()).encoded
        let result = try PreviewRecord.decode(one + close)
        XCTAssertEqual(result.map(\.stream), [0x12345678, 1])
        XCTAssertEqual(result.map(\.port), [0x9abc, 0])
        XCTAssertEqual(result.map(\.data), [Data([0, 255]), Data()])
        XCTAssertThrowsError(try PreviewRecord.decode(one.dropLast()))
        XCTAssertThrowsError(try PreviewRecord.decode(Data(repeating: 0, count: 10)))
        XCTAssertThrowsError(try PreviewRecord.decode(one + Data([0])))
    }

    @MainActor
    func testProxyChallengesBeforeAskingAndCannotOpenOtherHosts() async throws {
        let (events, output) = AsyncStream<LocalPreviewChannel.Event>.makeStream()
        let channel = LocalPreviewChannel(events: events, send: { _ in
            XCTFail("No unauthorized socket may reach the Mac")
            return false
        }, close: { output.finish() })
        var asked: [UInt16] = []
        let proxy = try LocalWebProxy(channel: channel) { port in asked.append(port); return false }
        defer { proxy.stop() }
        let port = await withCheckedContinuation { ready in proxy.start { ready.resume(returning: $0) } }
        func response(_ host: String, password: String = "") async -> String {
            let conn = NWConnection(host: "127.0.0.1", port: NWEndpoint.Port(rawValue: port)!, using: .tcp)
            conn.start(queue: .global())
            defer { conn.cancel() }
            let auth = Data("AskHuman:\(password)".utf8).base64EncodedString()
            let request = "CONNECT \(host) HTTP/1.1\r\nProxy-Authorization: Basic \(auth)\r\n\r\n"
            conn.send(content: Data(request.utf8), completion: .idempotent)
            return await withCheckedContinuation { answer in
                conn.receive(minimumIncompleteLength: 1, maximumLength: 1024) { data, _, _, _ in
                    answer.resume(returning: String(decoding: data ?? Data(), as: UTF8.self))
                }
            }
        }
        let bad = await response("localhost:3000")
        let other = await response("example.com:3000", password: proxy.password)
        XCTAssertTrue(bad.contains("407 Proxy Authentication Required"))
        XCTAssertTrue(other.contains("403 Forbidden"))
        XCTAssertTrue(asked.isEmpty)
        let denied = await response("localhost:3001", password: proxy.password)
        XCTAssertTrue(denied.contains("403 Forbidden"))
        XCTAssertEqual(asked, [3001])
    }
}
