import XCTest
import AHProtocol
@testable import AHCore

final class AttachmentLinkTests: XCTestCase {
    func testReadingTheDocumentNeverAsksAboutLinksAndOnlyATapResolvesOne() async throws {
        let h = Harness()
        h.mac.caps.attachmentLinks = true
        await h.pair()
        let data = Data((0..<100).map { "[file](doc-\($0).md)" }.joined(separator: "\n").utf8)
        let page = AssetRef(assetId: Bytes.newId(), name: "README.md", size: UInt64(data.count), mime: "text/markdown", isImage: false)
        h.mac.register(asset: page.assetId, data: data)
        let engine = h.engine, macId = h.mac.macId
        let url = try await finish(Task { try await engine.download(macId: macId, asset: page) { _ in } })
        XCTAssertEqual(try Data(contentsOf: url), data)
        XCTAssertTrue(h.mac.received(AssetLinkGet.type).isEmpty)
        let key = try XCTUnwrap(InlineRef.normalize("doc-91.md")?.refKey)
        let task = Task { try await engine.attachmentLink(macId: macId, assetId: page.assetId, refKey: key) }
        await eventually { h.mac.received(AssetLinkGet.type).count == 1 }
        let request = try XCTUnwrap(h.mac.received(AssetLinkGet.type).first).body(as: AssetLinkGet.self)
        XCTAssertEqual(request.assetId, page.assetId)
        XCTAssertEqual(request.refKey, key)
        let linked = AssetRef(assetId: Bytes.newId(), name: "doc-91.md", size: 4, mime: "text/markdown", isImage: false)
        h.mac.register(asset: linked.assetId, data: Data("test".utf8))
        await h.mac.sendDown(AssetLink(reqId: request.reqId, asset: linked), to: h.phoneId)
        let target = try await finish(task)
        XCTAssertEqual(target, linked)
        XCTAssertEqual(h.mac.received(AssetGet.type).count, 1)
        for _ in 0..<2 {
            let file = try await finish(Task { try await engine.download(macId: macId, asset: target) { _ in } })
            XCTAssertEqual(try Data(contentsOf: file), Data("test".utf8))
        }
        XCTAssertEqual(try h.mac.received(AssetGet.type).map { try $0.body(as: AssetGet.self).assetId }, [page.assetId, linked.assetId])
    }

    func testOlderMacGetsNoLinkRequest() async {
        let h = Harness()
        await h.pair()
        do {
            _ = try await h.engine.attachmentLink(macId: h.mac.macId, assetId: "parent", refKey: "key")
            XCTFail("Expected unsupported")
        } catch {
            XCTAssertEqual(error as? BackendError, .rejected("unsupported"))
        }
        XCTAssertTrue(h.mac.received(AssetLinkGet.type).isEmpty)
    }
}
