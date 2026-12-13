import CryptoKit
import XCTest
@testable import AHCore
@testable import AHProtocol

final class HtmlDownloadTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory.appendingPathComponent("ah-html-\(UUID())")
    private var index: HtmlBlockIndex { HtmlBlockIndex(directory: directory, macId: "mac-one") }

    override func setUpWithError() throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try FileManager.default.removeItem(at: directory)
    }

    private func map(_ parts: [Data]) -> Data {
        var result = Data()
        for part in parts {
            withUnsafeBytes(of: UInt32(part.count).bigEndian) { result.append(contentsOf: $0) }
            result.append(contentsOf: SHA256.hash(data: part))
        }
        return result
    }

    private func header(_ request: HtmlGet, hash: String? = nil, deflated: Bool = false,
                        part: UInt64 = 0, total: UInt64 = 1) -> HtmlChunk {
        HtmlChunk(assetId: request.assetId, ticket: request.ticket, index: part, total: total, deflated: deflated, sha256: hash)
    }

    func testReuseReadsTheExistingFileAndSkipsCorruptOrEvictedBlocks() throws {
        let a = Data(repeating: 91, count: 8192)
        let b = Data(repeating: 37, count: 4096)
        let id = Bytes.newId()
        let url = directory.appendingPathComponent(id)
        try (a + b).write(to: url)
        let previous = map([a, b])
        index.record(assetId: id, map: previous)
        let blocks = try HtmlBlock.parse(previous)
        XCTAssertEqual(index.reuse(blocks).count, 2)
        let other = HtmlBlockIndex(directory: directory, macId: "mac-two")
        XCTAssertTrue(other.reuse(blocks).isEmpty)
        try (Data(repeating: 0, count: a.count) + b).write(to: url)
        XCTAssertEqual(index.reuse(blocks), [blocks[1].hash: b])
        try FileManager.default.removeItem(at: url)
        XCTAssertTrue(index.reuse(blocks).isEmpty)
    }

    func testChangedPrefixAndRepeatedBlocksAreReconstructedInOrder() throws {
        let oldId = Bytes.newId(), newId = Bytes.newId()
        let old = Data(repeating: 1, count: 65536)
        try old.write(to: directory.appendingPathComponent(oldId))
        index.record(assetId: oldId, map: map([old]))
        let a = Data(repeating: 0xff, count: 4100)
        let b = Data(repeating: 0, count: 16384)
        let expected = a + old + a + b + old
        let download = HtmlDownload()
        let request = download.request(assetId: newId)
        XCTAssertTrue(request.ranges.isEmpty)
        let hash = Bytes.hex(Data(SHA256.hash(data: expected)))
        guard case .more = try download.receive(header(request, hash: hash), data: map([a, old, a, b, old]), index: index) else {
            return XCTFail("new content is missing")
        }
        let next = download.request(assetId: newId)
        XCTAssertNotEqual(next.ticket, request.ticket)
        XCTAssertEqual(next.ranges, [HtmlRange(start: 0, size: a.count), HtmlRange(start: a.count * 2 + old.count, size: b.count)])
        let packet = AHEnvelope.compress(a + b)
        guard case .complete(let bytes) = try download.receive(header(next, deflated: true), data: packet, index: index) else {
            return XCTFail("incomplete reconstruction")
        }
        XCTAssertEqual(bytes, expected)
        XCTAssertEqual(download.digest, hash)
    }

    func testInvalidMapsAndDamagedWindowsNeverComplete() throws {
        let data = Data(repeating: 5, count: 4096)
        XCTAssertThrowsError(try HtmlBlock.parse(Data()))
        XCTAssertThrowsError(try HtmlBlock.parse(map([data]).dropLast()))
        XCTAssertThrowsError(try HtmlBlock.parse(map([Data(), data])))
        XCTAssertThrowsError(try HtmlBlock.parse(map([Data(repeating: 0, count: 65537)])))
        for (damaged, compressed) in [(Data(repeating: 9, count: 4096), false), (AHEnvelope.compress(data + data), true)] {
            let download = HtmlDownload()
            let request = download.request(assetId: "id")
            _ = try download.receive(header(request, hash: Bytes.hex(Data(SHA256.hash(data: data)))), data: map([data]), index: index)
            let next = download.request(assetId: "id")
            XCTAssertThrowsError(try download.receive(header(next, deflated: compressed), data: damaged, index: index))
        }
    }
}
